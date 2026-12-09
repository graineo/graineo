//! Safe reader for PyTorch checkpoints (`.pth`, the zip format of `torch.save`): only tensors, no code.
//!
//! A checkpoint is a zip archive with a pickle record (`data.pkl`) that describes the tensors and one entry per
//! storage (`data/<key>`, raw little-endian values). Running the pickle with Python's `pickle` would execute
//! whatever it names; this reader instead interprets the record with a small pickle machine that knows only the
//! opcodes a state dict uses and only these callables:
//!
//! - `collections.OrderedDict` (the dicts),
//! - `torch._utils._rebuild_tensor_v2` (a tensor: storage, offset, shape, strides),
//! - `torch.<Type>Storage` (storage types, only as an argument of a persistent ID).
//!
//! Every other global, opcode or shape is an error. The checkpoint itself is pinned by size and SHA-256 before it
//! is read (module download), so this is a second line of defence, not the only one.
//!
//! Used at installation ([`crate::module::Derived`]) to turn a checkpoint into Safetensors: the app reads only
//! Safetensors afterwards.

use std::collections::HashMap;
use std::path::Path;

/// Element type of a storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dtype {
    F32,
    F16,
    Bf16,
    I64,
    I32,
    U8,
    Bool,
}

impl Dtype {
    fn from_storage(name: &str) -> Option<Dtype> {
        Some(match name {
            "FloatStorage" => Dtype::F32,
            "HalfStorage" => Dtype::F16,
            "BFloat16Storage" => Dtype::Bf16,
            "LongStorage" => Dtype::I64,
            "IntStorage" => Dtype::I32,
            "ByteStorage" => Dtype::U8,
            "BoolStorage" => Dtype::Bool,
            _ => return None,
        })
    }

    pub fn size(self) -> usize {
        match self {
            Dtype::F32 | Dtype::I32 => 4,
            Dtype::F16 | Dtype::Bf16 => 2,
            Dtype::I64 => 8,
            Dtype::U8 | Dtype::Bool => 1,
        }
    }
}

/// One tensor of a checkpoint: where its values are.
#[derive(Clone, Debug, PartialEq)]
pub struct TensorRef {
    pub name: String,
    pub dtype: Dtype,
    /// key of the storage (`data/<key>` in the archive)
    pub storage: String,
    /// offset into the storage, in elements
    pub offset: usize,
    pub shape: Vec<usize>,
    /// strides in elements
    pub stride: Vec<usize>,
}

impl TensorRef {
    pub fn numel(&self) -> usize {
        self.shape.iter().product()
    }
}

/// Values on the stack of the pickle machine.
#[derive(Clone, Debug)]
enum V {
    Mark,
    None,
    /// booleans and floats only occur as arguments that are not needed (e.g. `requires_grad`)
    Bool,
    Int(i64),
    Float,
    Str(String),
    Tuple(Vec<V>),
    List(Vec<V>),
    Dict(Vec<(V, V)>),
    /// an allowed callable
    Global(Global),
    /// a storage named by a persistent ID
    Storage(Dtype, String),
    Tensor { dtype: Dtype, storage: String, offset: usize, shape: Vec<usize>, stride: Vec<usize> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Global {
    OrderedDict,
    RebuildTensor,
    StorageType(Dtype),
}

fn global(module: &str, name: &str) -> Result<Global, String> {
    match (module, name) {
        ("collections", "OrderedDict") => Ok(Global::OrderedDict),
        ("torch._utils", "_rebuild_tensor_v2") => Ok(Global::RebuildTensor),
        ("torch", n) if Dtype::from_storage(n).is_some() => Ok(Global::StorageType(Dtype::from_storage(n).unwrap())),
        _ => Err(format!("pth: {module}.{name} is not allowed")),
    }
}

fn usize_of(v: &V) -> Result<usize, String> {
    match v {
        V::Int(i) if *i >= 0 => Ok(*i as usize),
        _ => Err("pth: expected a non-negative integer".into()),
    }
}

fn usizes(v: &V) -> Result<Vec<usize>, String> {
    match v {
        V::Tuple(x) => x.iter().map(usize_of).collect(),
        _ => Err("pth: expected a tuple of integers".into()),
    }
}

/// Bounds against hostile records (a state dict needs far less).
const MAX_STACK: usize = 1 << 20;
const MAX_MEMO: usize = 1 << 20;
const MAX_DIMS: usize = 8;

/// Interpret a pickle record of a state dict; returns the root value.
fn unpickle(p: &[u8]) -> Result<V, String> {
    let mut stack: Vec<V> = Vec::new();
    let mut memo: HashMap<u32, V> = HashMap::new();
    let mut i = 0usize;
    let take = |i: &mut usize, n: usize| -> Result<&[u8], String> {
        let s = p.get(*i..*i + n).ok_or("pth: record truncated")?;
        *i += n;
        Ok(s)
    };
    fn pop(stack: &mut Vec<V>) -> Result<V, String> {
        stack.pop().ok_or_else(|| "pth: stack empty".to_string())
    }
    fn pop_mark(stack: &mut Vec<V>) -> Result<Vec<V>, String> {
        let m = stack.iter().rposition(|v| matches!(v, V::Mark)).ok_or("pth: mark missing")?;
        let items = stack.split_off(m + 1);
        stack.pop();
        Ok(items)
    }
    fn set_items(d: &mut V, items: Vec<V>) -> Result<(), String> {
        let V::Dict(entries) = d else { return Err("pth: items set on a non-dict".into()) };
        if items.len() % 2 != 0 {
            return Err("pth: odd number of dict items".into());
        }
        let mut it = items.into_iter();
        while let (Some(k), Some(v)) = (it.next(), it.next()) {
            entries.push((k, v));
        }
        Ok(())
    }
    loop {
        if stack.len() > MAX_STACK || memo.len() > MAX_MEMO {
            return Err("pth: record too large".into());
        }
        let op = *take(&mut i, 1)?.first().unwrap();
        match op {
            0x80 => {
                // PROTO
                let v = take(&mut i, 1)?[0];
                if v > 5 {
                    return Err(format!("pth: pickle protocol {v} not supported"));
                }
            }
            0x95 => {
                // FRAME (length only; the record is read whole)
                take(&mut i, 8)?;
            }
            b'.' => return pop(&mut stack),
            b'(' => stack.push(V::Mark),
            b'N' => stack.push(V::None),
            0x88 => stack.push(V::Bool),
            0x89 => stack.push(V::Bool),
            b'K' => stack.push(V::Int(take(&mut i, 1)?[0] as i64)),
            b'M' => {
                let b = take(&mut i, 2)?;
                stack.push(V::Int(u16::from_le_bytes([b[0], b[1]]) as i64))
            }
            b'J' => {
                let b = take(&mut i, 4)?;
                stack.push(V::Int(i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64))
            }
            0x8a => {
                // LONG1
                let n = take(&mut i, 1)?[0] as usize;
                let b = take(&mut i, n)?;
                if n > 8 {
                    return Err("pth: integer too large".into());
                }
                let mut v: i64 = 0;
                for (k, &x) in b.iter().enumerate() {
                    v |= (x as i64) << (8 * k);
                }
                if n > 0 && n < 8 && b[n - 1] & 0x80 != 0 {
                    v -= 1i64 << (8 * n);
                }
                stack.push(V::Int(v))
            }
            b'G' => {
                take(&mut i, 8)?;
                stack.push(V::Float)
            }
            b'X' | 0x8c => {
                // BINUNICODE / SHORT_BINUNICODE
                let n = if op == b'X' {
                    let b = take(&mut i, 4)?;
                    u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
                } else {
                    take(&mut i, 1)?[0] as usize
                };
                let s = std::str::from_utf8(take(&mut i, n)?).map_err(|_| "pth: invalid text")?;
                stack.push(V::Str(s.to_string()))
            }
            b'c' => {
                // GLOBAL "module\nname\n"
                let mut line = || -> Result<String, String> {
                    let end = p[i..].iter().position(|&b| b == b'\n').ok_or("pth: global truncated")?;
                    let s = std::str::from_utf8(&p[i..i + end]).map_err(|_| "pth: invalid global")?.to_string();
                    i += end + 1;
                    Ok(s)
                };
                let (m, n) = (line()?, line()?);
                stack.push(V::Global(global(&m, &n)?))
            }
            b')' => stack.push(V::Tuple(Vec::new())),
            b']' => stack.push(V::List(Vec::new())),
            b'}' => stack.push(V::Dict(Vec::new())),
            b't' => {
                let items = pop_mark(&mut stack)?;
                stack.push(V::Tuple(items))
            }
            0x85..=0x87 => {
                let n = (op - 0x84) as usize;
                if stack.len() < n {
                    return Err("pth: stack empty".into());
                }
                let items = stack.split_off(stack.len() - n);
                if items.iter().any(|v| matches!(v, V::Mark)) {
                    return Err("pth: mark in tuple".into());
                }
                stack.push(V::Tuple(items))
            }
            b'a' => {
                let v = pop(&mut stack)?;
                match stack.last_mut() {
                    Some(V::List(l)) => l.push(v),
                    _ => return Err("pth: append to a non-list".into()),
                }
            }
            b'e' => {
                let items = pop_mark(&mut stack)?;
                match stack.last_mut() {
                    Some(V::List(l)) => l.extend(items),
                    _ => return Err("pth: append to a non-list".into()),
                }
            }
            b's' => {
                let v = pop(&mut stack)?;
                let k = pop(&mut stack)?;
                set_items(stack.last_mut().ok_or("pth: stack empty")?, vec![k, v])?
            }
            b'u' => {
                let items = pop_mark(&mut stack)?;
                set_items(stack.last_mut().ok_or("pth: stack empty")?, items)?
            }
            b'q' | b'r' | 0x94 => {
                // BINPUT / LONG_BINPUT / MEMOIZE
                let key = match op {
                    b'q' => take(&mut i, 1)?[0] as u32,
                    b'r' => {
                        let b = take(&mut i, 4)?;
                        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
                    }
                    _ => memo.len() as u32,
                };
                let top = stack.last().ok_or("pth: stack empty")?.clone();
                memo.insert(key, top);
            }
            b'h' | b'j' => {
                let key = if op == b'h' {
                    take(&mut i, 1)?[0] as u32
                } else {
                    let b = take(&mut i, 4)?;
                    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
                };
                stack.push(memo.get(&key).cloned().ok_or("pth: unknown memo entry")?)
            }
            b'Q' => {
                // BINPERSID: ('storage', <StorageType>, key, location, numel)
                let pid = pop(&mut stack)?;
                let V::Tuple(t) = pid else { return Err("pth: persistent ID is not a tuple".into()) };
                match t.as_slice() {
                    [V::Str(kind), V::Global(Global::StorageType(dt)), V::Str(key), _, _] if kind == "storage" => {
                        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                            return Err("pth: invalid storage key".into());
                        }
                        stack.push(V::Storage(*dt, key.clone()))
                    }
                    _ => return Err("pth: unknown persistent ID".into()),
                }
            }
            b'R' => {
                let args = pop(&mut stack)?;
                let f = pop(&mut stack)?;
                let V::Tuple(a) = args else { return Err("pth: arguments are not a tuple".into()) };
                let v = match f {
                    V::Global(Global::OrderedDict) if a.is_empty() => V::Dict(Vec::new()),
                    V::Global(Global::RebuildTensor) if (6..=7).contains(&a.len()) => {
                        let V::Storage(dtype, storage) = &a[0] else { return Err("pth: tensor without storage".into()) };
                        let (offset, shape, stride) = (usize_of(&a[1])?, usizes(&a[2])?, usizes(&a[3])?);
                        if shape.len() != stride.len() || shape.len() > MAX_DIMS {
                            return Err("pth: tensor shape and strides differ".into());
                        }
                        V::Tensor { dtype: *dtype, storage: storage.clone(), offset, shape, stride }
                    }
                    _ => return Err("pth: call not allowed".into()),
                };
                stack.push(v)
            }
            b'b' => {
                // BUILD: state of an OrderedDict (its `_metadata`) is not needed and dropped
                let _state = pop(&mut stack)?;
                if !matches!(stack.last(), Some(V::Dict(_))) {
                    return Err("pth: build on a non-dict".into());
                }
            }
            _ => return Err(format!("pth: opcode 0x{op:02x} not allowed")),
        }
    }
}

/// The tensors of a checkpoint archive, in the order of the record. A dict whose only entry is another dict
/// (`{'params': …}`, `{'state_dict': …}`) is unwrapped.
pub fn tensors(zip: &[u8]) -> Result<Vec<TensorRef>, String> {
    let pkl = crate::module::zip_entry(zip, "/data.pkl", 64 << 20)?;
    let mut root = unpickle(&pkl)?;
    loop {
        match root {
            V::Dict(ref d) if d.len() == 1 && matches!(d[0].1, V::Dict(_)) => root = d[0].1.clone(),
            _ => break,
        }
    }
    let V::Dict(entries) = root else { return Err("pth: no state dict".into()) };
    let mut out = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        let V::Str(name) = k else { return Err("pth: tensor name is not text".into()) };
        let V::Tensor { dtype, storage, offset, shape, stride } = v else { return Err(format!("pth: {name} is not a tensor")) };
        out.push(TensorRef { name, dtype, storage, offset, shape, stride });
    }
    Ok(out)
}

/// The values of one f32 tensor, contiguous (row-major), from its storage bytes.
pub fn f32_values(t: &TensorRef, storage: &[u8]) -> Result<Vec<f32>, String> {
    if t.dtype != Dtype::F32 {
        return Err(format!("pth: {} is not f32", t.name));
    }
    let len = storage.len() / 4;
    let at = |e: usize| -> Result<f32, String> {
        let b = storage.get(e * 4..e * 4 + 4).ok_or_else(|| format!("pth: {} outside its storage", t.name))?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let n = t.numel();
    // last element touched must lie inside the storage
    let last = t.offset + t.shape.iter().zip(&t.stride).map(|(s, st)| s.saturating_sub(1) * st).sum::<usize>();
    if n > 0 && last >= len {
        return Err(format!("pth: {} outside its storage", t.name));
    }
    let mut out = Vec::with_capacity(n);
    let mut idx = vec![0usize; t.shape.len()];
    for _ in 0..n {
        let e = t.offset + idx.iter().zip(&t.stride).map(|(i, s)| i * s).sum::<usize>();
        out.push(at(e)?);
        for d in (0..idx.len()).rev() {
            idx[d] += 1;
            if idx[d] < t.shape[d] {
                break;
            }
            idx[d] = 0;
        }
    }
    Ok(out)
}

/// Turn a checkpoint into Safetensors: the f32 tensors for which `keep` holds, names sorted (same input, same
/// output). Tensors of other types (e.g. index buffers) must be left out by `keep`.
pub fn to_safetensors(src: &Path, out: &Path, keep: &dyn Fn(&str) -> bool) -> Result<(), String> {
    let zip = std::fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let mut list: Vec<TensorRef> = tensors(&zip)?.into_iter().filter(|t| keep(&t.name)).collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    let mut storages: HashMap<String, Vec<u8>> = HashMap::new();
    let mut named: Vec<(String, Vec<usize>, Vec<u8>)> = Vec::with_capacity(list.len());
    for t in &list {
        if !storages.contains_key(&t.storage) {
            let b = crate::module::zip_entry(&zip, &format!("/data/{}", t.storage), 1 << 31)?;
            storages.insert(t.storage.clone(), b);
        }
        let v = f32_values(t, &storages[&t.storage])?;
        named.push((t.name.clone(), t.shape.clone(), v.iter().flat_map(|x| x.to_le_bytes()).collect()));
    }
    crate::semantic::write_safetensors(out, &named)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pickle of `{'params': OrderedDict([('w', tensor(storage '0', offset 1, shape (2, 2), stride (1, 2)))])}`
    /// written opcode by opcode the way `torch.save` does.
    fn record(global_module: &str) -> Vec<u8> {
        let mut p = vec![0x80, 2, b'}', b'q', 0];
        let s = |p: &mut Vec<u8>, t: &str| {
            p.push(b'X');
            p.extend_from_slice(&(t.len() as u32).to_le_bytes());
            p.extend_from_slice(t.as_bytes());
        };
        s(&mut p, "params");
        p.extend_from_slice(format!("c{global_module}\nOrderedDict\n").as_bytes());
        p.extend_from_slice(&[b')', b'R', b'(']);
        s(&mut p, "w");
        p.extend_from_slice(b"ctorch._utils\n_rebuild_tensor_v2\n");
        p.extend_from_slice(&[b'(', b'(']);
        s(&mut p, "storage");
        p.extend_from_slice(b"ctorch\nFloatStorage\n");
        s(&mut p, "0");
        s(&mut p, "cpu");
        p.extend_from_slice(&[b'K', 5, b't', b'Q', b'K', 1, b'K', 2, b'K', 2, 0x86, b'K', 1, b'K', 2, 0x86, 0x89]);
        p.extend_from_slice(b"ccollections\nOrderedDict\n");
        p.extend_from_slice(&[b')', b'R', b't', b'R', b'u', b's', b'.']);
        p
    }

    #[test]
    fn reads_a_state_dict_and_strides() {
        let root = unpickle(&record("collections")).unwrap();
        let V::Dict(d) = root else { panic!() };
        let V::Dict(inner) = &d[0].1 else { panic!() };
        let V::Tensor { offset, shape, stride, .. } = &inner[0].1 else { panic!() };
        assert_eq!((*offset, shape.clone(), stride.clone()), (1, vec![2, 2], vec![1, 2]));
        let t = TensorRef { name: "w".into(), dtype: Dtype::F32, storage: "0".into(), offset: 1, shape: vec![2, 2], stride: vec![1, 2] };
        let storage: Vec<u8> = [9.0f32, 1.0, 2.0, 3.0, 4.0].iter().flat_map(|x| x.to_le_bytes()).collect();
        // transposed view of [1 2; 3 4] (column-major) read row-major
        assert_eq!(f32_values(&t, &storage).unwrap(), vec![1.0, 3.0, 2.0, 4.0]);
        let short = &storage[..16];
        assert!(f32_values(&t, short).is_err());
    }

    #[test]
    fn refuses_other_globals_and_opcodes() {
        assert!(unpickle(&record("os")).unwrap_err().contains("not allowed"));
        let mut p = record("collections");
        // INST opcode ('i') is never allowed
        p.insert(2, b'i');
        assert!(unpickle(&p).is_err());
        assert!(unpickle(b"cbuiltins\neval\n").is_err());
        assert!(unpickle(&[0x80, 2, b'R']).is_err());
    }

    #[test]
    fn random_records_never_panic() {
        let base = record("collections");
        let mut s = 1u32;
        for _ in 0..20_000 {
            let mut p = base.clone();
            for _ in 0..3 {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (s >> 8) as usize % p.len();
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                match s % 3 {
                    0 => p[at] = (s >> 16) as u8,
                    1 => p.truncate(at),
                    _ => p.insert(at, (s >> 16) as u8),
                }
                if p.is_empty() {
                    break;
                }
            }
            let _ = unpickle(&p);
        }
    }
}
