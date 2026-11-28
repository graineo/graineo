//! Interleaved lanes decoder against the reference decoder: real files (Merrill, Classic TRUE) from
//! `GRAINEO_X3F_LANES_FILES` (paths separated by `:`, skipped without it) for several thread counts, and
//! synthetic streams, intact and damaged.

#[test]
fn lanes_equal_reference_on_files() {
    let Ok(list) = std::env::var("GRAINEO_X3F_LANES_FILES") else {
        eprintln!("GRAINEO_X3F_LANES_FILES not set, skipped");
        return;
    };
    let mut n_files = 0;
    for path in list.split(':').filter(|p| !p.is_empty()) {
        let f = x3f::X3fFile::open(path).unwrap();
        let Ok(reference) = x3f_entropy::with_threads(1, || f.decode_raw_reference()) else {
            eprintln!("{path}: no TRUE RAW, skipped");
            continue;
        };
        for n in [1, 4, 6, 8, 16] {
            let r = x3f_entropy::with_threads(n, || f.decode_raw()).unwrap();
            assert!(r.planes == reference.planes, "{path}: lanes differ with {n} threads");
        }
        n_files += 1;
        eprintln!("{path}: same");
    }
    eprintln!("{n_files} files equal");
}

#[test]
fn lanes_equal_reference_synthetic() {
    use x3f::huffman::TrueHuffman;
    // complete TRUE-like table: symbol = number of difference bits
    let pairs: [(u8, u8); 13] =
        [(3, 0x00), (3, 0x20), (3, 0x40), (3, 0x60), (3, 0x80), (3, 0xa0), (4, 0xc0), (5, 0xd0), (6, 0xd8), (7, 0xdc), (8, 0xde), (8, 0xdf), (3, 0xe0)];
    let mut state = 0x1234_5678_9abc_def0u64;
    let mut rnd = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let huff = TrueHuffman::new(&pairs).unwrap();
    let lut = x3f::true_lanes::Lut::new(&huff);
    let mut accepted = 0;
    for case in 0..60 {
        let (rows, cols) = (256 + (rnd() % 200) as usize, 600 + (rnd() % 900) as usize);
        // encode random differences; wide ones rarely, so values mostly stay in 16 bits
        let mut bits: Vec<bool> = Vec::new();
        for _ in 0..rows * cols {
            let d = if rnd() % 97 == 0 { (rnd() % 601) as i32 - 300 } else { (rnd() % 15) as i32 - 7 };
            let nb = if d == 0 { 0 } else { 32 - d.unsigned_abs().leading_zeros() };
            let (len, code) = pairs[nb as usize];
            bits.extend((0..len).map(|i| code >> (7 - i) & 1 == 1));
            let v = if d > 0 { d as u32 } else { (d + (1 << nb) - 1) as u32 };
            bits.extend((0..nb).rev().map(|i| v >> i & 1 == 1));
        }
        let mut data: Vec<u8> = bits.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, &b)| a | (b as u8) << (7 - i))).collect();
        if case % 5 == 4 {
            let cut = 1 + (rnd() % 50) as usize;
            data.truncate(data.len() - cut);
        }
        if case % 3 == 1 {
            for _ in 0..1 + rnd() % 20 {
                let i = (rnd() as usize) % data.len();
                data[i] = rnd() as u8;
            }
        }
        let s = 2000 + (rnd() % 2000) as i32;
        let mut out = vec![0u16; rows * cols];
        let lanes = x3f::true_lanes::decode_plane(&lut, &data, s, rows, cols, &mut out, 1 + case % 2);
        let mut reference = vec![0u16; rows * cols];
        let mut clamped = false;
        let res = x3f::huffman::decode_true_stream(&huff, &data, s, rows, cols, |r, c, v| {
            clamped |= !(0..=0xffff).contains(&v);
            reference[r * cols + c] = v.clamp(0, 0xffff) as u16;
            true
        });
        if lanes.is_some() {
            assert!(matches!(res, Ok(None)) && !clamped, "case {case}: lanes accepted a stream the reference rejects");
            assert!(out == reference, "case {case}: values differ");
            accepted += 1;
        } else {
            assert!(case % 3 == 1 || case % 5 == 4 || clamped, "case {case}: intact stream refused");
        }
    }
    assert!(accepted >= 20, "only {accepted} streams accepted");
}
