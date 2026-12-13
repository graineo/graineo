//! Frames on the wire between interface and core: a serde head and the byte buffers it refers to by index.


/// One message on the wire: the serde head and the buffers it refers to by index.
#[derive(Debug, Default)]
pub struct Frame {
    pub head: String,
    pub buffers: Vec<Vec<u8>>,
}

/// What carries frames to the other side.
pub trait Transport: Send + Sync {
    fn send(&self, frame: Frame);
}

impl Frame {
    /// The frame as one byte block (head length, head, buffer count, each buffer with its length; little endian
    /// u32), for hosts that move one block per message (the browser's engine worker).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + self.head.len() + self.buffers.iter().map(|b| b.len() + 4).sum::<usize>());
        out.extend_from_slice(&(self.head.len() as u32).to_le_bytes());
        out.extend_from_slice(self.head.as_bytes());
        out.extend_from_slice(&(self.buffers.len() as u32).to_le_bytes());
        for b in &self.buffers {
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        }
        out
    }

    /// The frame of [`Frame::to_bytes`]; `None` when the block is cut off or the head is no text.
    pub fn from_bytes(b: &[u8]) -> Option<Frame> {
        fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
            let (h, t) = (b.get(..n)?, b.get(n..)?);
            *b = t;
            Some(h)
        }
        fn len(b: &mut &[u8]) -> Option<usize> {
            Some(u32::from_le_bytes(take(b, 4)?.try_into().ok()?) as usize)
        }
        let mut b = b;
        let n = len(&mut b)?;
        let head = String::from_utf8(take(&mut b, n)?.to_vec()).ok()?;
        let count = len(&mut b)?;
        let mut buffers = Vec::with_capacity(count.min(64));
        for _ in 0..count {
            let n = len(&mut b)?;
            buffers.push(take(&mut b, n)?.to_vec());
        }
        Some(Frame { head, buffers })
    }
}

// ───────────────────────────────────────────── encoding with buffers on the side

/// Who receives the handles of loaded photos decoded from a frame: called with the photo when its last handle drops.
pub use crate::docs::Teller;

#[derive(Default)]
struct Context {
    /// encoding: buffers taken out; decoding: buffers to hand out
    buffers: Vec<Option<Vec<u8>>>,
    teller: Option<Teller>,
    active: bool,
}

thread_local! {
    static CONTEXT: std::cell::RefCell<Context> = std::cell::RefCell::new(Context::default());
}

fn with_context<R>(ctx: Context, f: impl FnOnce() -> R) -> (R, Context) {
    let old = CONTEXT.with(|c| c.replace(Context { active: true, ..ctx }));
    let r = f();
    let ctx = CONTEXT.with(|c| c.replace(old));
    (r, ctx)
}

/// Encode `msg` (its bulk fields go into the frame's buffers).
pub fn encode<T: serde::Serialize>(msg: &T) -> Result<Frame, String> {
    let (head, ctx) = with_context(Context::default(), || serde_json::to_string(msg));
    let head = head.map_err(|e| e.to_string())?;
    Ok(Frame { head, buffers: ctx.buffers.into_iter().map(Option::unwrap_or_default).collect() })
}

/// Decode a frame; handles of loaded photos in it tell the core through `teller`.
pub fn decode<T: serde::de::DeserializeOwned>(frame: Frame, teller: Option<Teller>) -> Result<T, String> {
    let ctx = Context { buffers: frame.buffers.into_iter().map(Some).collect(), teller, active: true };
    with_context(ctx, || serde_json::from_str(&frame.head)).0.map_err(|e| e.to_string())
}

/// Encoding: is a frame being written (ownership of handles moves over the wire)?
pub fn encoding() -> bool {
    CONTEXT.with(|c| c.borrow().active)
}

/// Decoding: the teller of the frame being read.
pub fn teller() -> Option<Teller> {
    CONTEXT.with(|c| c.borrow().teller.clone())
}

/// Serde helpers for heavy fields (`#[serde(with = "engine::frame::bulk")]`): inside [`encode`]/[`decode`] the
/// bytes travel as a buffer of the frame (`{"b": index}`), elsewhere inline as before.
pub mod bulk {
    use super::CONTEXT;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// Plain data a buffer holds.
    pub trait Bulk: Sized {
        fn bytes(&self) -> &[u8];
        fn from_bytes(b: Vec<u8>) -> Self;
    }

    impl Bulk for Vec<u8> {
        fn bytes(&self) -> &[u8] {
            self
        }
        fn from_bytes(b: Vec<u8>) -> Self {
            b
        }
    }

    impl Bulk for Vec<half::f16> {
        fn bytes(&self) -> &[u8] {
            bytemuck::cast_slice(self)
        }
        fn from_bytes(b: Vec<u8>) -> Self {
            bytemuck::pod_collect_to_vec(&b)
        }
    }

    impl Bulk for std::sync::Arc<Vec<u8>> {
        fn bytes(&self) -> &[u8] {
            self
        }
        fn from_bytes(b: Vec<u8>) -> Self {
            std::sync::Arc::new(b)
        }
    }

    /// A mask (one byte per value on the wire).
    impl Bulk for std::sync::Arc<Vec<bool>> {
        fn bytes(&self) -> &[u8] {
            // SAFETY: `bool` is one byte holding 0 or 1, the same bytes as `u8`
            unsafe { std::slice::from_raw_parts(self.as_ptr().cast::<u8>(), self.len()) }
        }
        fn from_bytes(b: Vec<u8>) -> Self {
            std::sync::Arc::new(b.into_iter().map(|v| v != 0).collect())
        }
    }

    /// A bulk field inside a composite value (tuples, lists, options of pixels): serialized like a field with
    /// `#[serde(with = "bulk")]`, see the modules below.
    pub struct Ref<'a, T: Bulk>(pub &'a T);

    impl<T: Bulk> Serialize for Ref<'_, T> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            serialize(self.0, s)
        }
    }

    /// The owned side of [`Ref`].
    pub struct Owned<T: Bulk>(pub T);

    impl<'de, T: Bulk> Deserialize<'de> for Owned<T> {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            deserialize(d).map(Owned)
        }
    }

    /// `(width, height, rgb)` of a small picture.
    pub mod image {
        use super::{Owned, Ref};
        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        pub fn serialize<S: Serializer>(v: &(usize, usize, Vec<u8>), s: S) -> Result<S::Ok, S::Error> {
            (v.0, v.1, Ref(&v.2)).serialize(s)
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<(usize, usize, Vec<u8>), D::Error> {
            let (w, h, Owned(b)) = <(usize, usize, Owned<Vec<u8>>)>::deserialize(d)?;
            Ok((w, h, b))
        }
    }

    /// The tiles of the film list: `(key, picture or none)`.
    pub mod named_images {
        use super::{Owned, Ref};
        use serde::{Deserialize, Deserializer, Serializer};

        type Tile = (String, Option<(usize, usize, Vec<u8>)>);
        pub fn serialize<S: Serializer>(v: &[Tile], s: S) -> Result<S::Ok, S::Error> {
            s.collect_seq(v.iter().map(|(k, p)| (k, p.as_ref().map(|(w, h, b)| (w, h, Ref(b))))))
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Tile>, D::Error> {
            let v = Vec::<(String, Option<(usize, usize, Owned<Vec<u8>>)>)>::deserialize(d)?;
            Ok(v.into_iter().map(|(k, p)| (k, p.map(|(w, h, Owned(b))| (w, h, b)))).collect())
        }
    }

    /// Pictures with a label in front: `(label, width, height, rgb)` (test strips).
    pub mod labelled_images {
        use super::{Owned, Ref};
        use serde::{Deserialize, Deserializer, Serializer};

        pub fn serialize<L: serde::Serialize, S: Serializer>(v: &[(L, usize, usize, Vec<u8>)], s: S) -> Result<S::Ok, S::Error> {
            s.collect_seq(v.iter().map(|(l, w, h, b)| (l, w, h, Ref(b))))
        }
        pub fn deserialize<'de, L: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Vec<(L, usize, usize, Vec<u8>)>, D::Error> {
            let v = Vec::<(L, usize, usize, Owned<Vec<u8>>)>::deserialize(d)?;
            Ok(v.into_iter().map(|(l, w, h, Owned(b))| (l, w, h, b)).collect())
        }
    }

    /// An optional bulk value (a mask that may be missing).
    pub mod option {
        use super::{Bulk, Owned, Ref};
        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        pub fn serialize<T: Bulk, S: Serializer>(v: &Option<T>, s: S) -> Result<S::Ok, S::Error> {
            v.as_ref().map(Ref).serialize(s)
        }
        pub fn deserialize<'de, T: Bulk, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
            Ok(Option::<Owned<T>>::deserialize(d)?.map(|Owned(v)| v))
        }
    }

    #[derive(Serialize)]
    enum ReprOut<'a> {
        #[serde(rename = "b")]
        Buffer(usize),
        #[serde(rename = "i")]
        Inline(&'a [u8]),
    }

    #[derive(Deserialize)]
    enum ReprIn {
        #[serde(rename = "b")]
        Buffer(usize),
        #[serde(rename = "i")]
        Inline(Vec<u8>),
    }

    pub fn serialize<T: Bulk, S: Serializer>(v: &T, s: S) -> Result<S::Ok, S::Error> {
        let index = CONTEXT.with(|c| {
            let mut c = c.borrow_mut();
            c.active.then(|| {
                c.buffers.push(Some(v.bytes().to_vec()));
                c.buffers.len() - 1
            })
        });
        match index {
            Some(i) => ReprOut::Buffer(i).serialize(s),
            None => ReprOut::Inline(v.bytes()).serialize(s),
        }
    }

    pub fn deserialize<'de, T: Bulk, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
        match ReprIn::deserialize(d)? {
            ReprIn::Inline(b) => Ok(T::from_bytes(b)),
            ReprIn::Buffer(i) => CONTEXT
                .with(|c| c.borrow_mut().buffers.get_mut(i).and_then(Option::take))
                .map(T::from_bytes)
                .ok_or_else(|| serde::de::Error::custom(format!("buffer {i} missing"))),
        }
    }
}

#[cfg(test)]
mod bytes_tests {
    use super::Frame;

    #[test]
    fn a_frame_survives_its_byte_block() {
        let f = Frame { head: "{\"a\":1}".into(), buffers: vec![vec![1, 2, 3], vec![], vec![9; 1000]] };
        let back = Frame::from_bytes(&f.to_bytes()).unwrap();
        assert_eq!(back.head, f.head);
        assert_eq!(back.buffers, f.buffers);
        assert!(Frame::from_bytes(&f.to_bytes()[..10]).is_none());
    }
}
