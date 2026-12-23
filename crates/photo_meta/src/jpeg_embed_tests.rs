//! Tests of `jpeg_embed` on files built here (nothing of the person's): real encodings (baseline, progressive, grey,
//! CMYK) with every kind of surrounding segment, and a seeded fuzz test over random damage.

use super::*;

fn pixels(w: usize, h: usize, n: usize) -> Vec<u8> {
    (0..w * h * n).map(|i| ((i * 7 + i / w * 3) % 251) as u8).collect()
}

#[derive(Clone, Copy)]
enum Kind {
    Baseline,
    Progressive,
    Grey,
    Cmyk,
}

fn encode(kind: Kind) -> Vec<u8> {
    use jpeg_encoder::{ColorType, Encoder};
    let (w, h) = (40usize, 24usize);
    let mut out = Vec::new();
    let mut e = Encoder::new(&mut out, 80);
    let (ct, n) = match kind {
        Kind::Baseline | Kind::Progressive => (ColorType::Rgb, 3),
        Kind::Grey => (ColorType::Luma, 1),
        Kind::Cmyk => (ColorType::Cmyk, 4),
    };
    e.set_progressive(matches!(kind, Kind::Progressive));
    e.encode(&pixels(w, h, n), w as u16, h as u16, ct).unwrap();
    out
}

fn seg(marker: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![0xFF, marker];
    v.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    v.extend_from_slice(payload);
    v
}

/// `jpeg` with the segments inserted behind its SOI and a leading JFIF segment (the order of real files).
fn with(jpeg: &[u8], segs: &[Vec<u8>]) -> Vec<u8> {
    let mut at = 2;
    if jpeg[2] == 0xFF && jpeg[3] == 0xE0 {
        at = 4 + u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize;
    }
    let mut v = jpeg[..at].to_vec();
    for s in segs {
        v.extend_from_slice(s);
    }
    v.extend_from_slice(&jpeg[at..]);
    v
}

fn exif_seg() -> Vec<u8> {
    // a little EXIF block with a MakerNote-like blob; the bytes only have to survive
    let mut p = b"Exif\0\0II*\0\x08\0\0\0".to_vec();
    p.extend((0..300u32).map(|i| (i * 13 % 256) as u8));
    seg(0xE1, &p)
}

fn xmp_seg(x: &str) -> Vec<u8> {
    seg(0xE1, &[XMP_ID, x.as_bytes()].concat())
}

fn ext_xmp_seg() -> Vec<u8> {
    seg(0xE1, &[EXT_XMP_ID, &[7u8; 40][..]].concat())
}

fn icc_segs() -> Vec<Vec<u8>> {
    (1..=3u8).map(|i| seg(0xE2, &[b"ICC_PROFILE\0".as_slice(), &[i, 3], &[i; 500]].concat())).collect()
}

const OLD_XMP: &str = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/><?xpacket end=\"w\"?>";
const NEW_XMP: &str = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"4\"/></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>";

fn new_iim() -> Vec<Dataset> {
    vec![(1, 90, vec![0x1B, 0x25, 0x47]), (2, 5, "Tränen".as_bytes().to_vec()), (2, 25, b"one".to_vec()), (2, 25, "zwei Ü".as_bytes().to_vec())]
}

fn latin1_iim() -> Vec<u8> {
    iim_encode(&[(2, 5, vec![b'T', 0xE4, b'x']), (2, 80, b"Someone".to_vec())]).unwrap()
}

fn irb_app13(extra_odd: bool) -> Vec<u8> {
    let mut r = irb_make(0x03ED, &[0, 72, 0, 0, 0, 72, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1]);
    r.extend(irb_make(IRB_IIM, &latin1_iim()));
    r.extend(irb_make(0x040C, &if extra_odd { vec![9u8; 31] } else { vec![9u8; 30] }));
    seg(0xED, &[PS_ID, &r].concat())
}

/// (name, file, expected refusal).
fn corpus() -> Vec<(String, Vec<u8>, Option<Refusal>)> {
    let mut v: Vec<(String, Vec<u8>, Option<Refusal>)> = Vec::new();
    let base = encode(Kind::Baseline);
    for (n, k) in [("baseline", Kind::Baseline), ("progressive", Kind::Progressive), ("grey", Kind::Grey), ("cmyk", Kind::Cmyk)] {
        let j = encode(k);
        v.push((format!("{n}"), j.clone(), None));
        v.push((format!("{n}+exif+icc"), with(&j, &[vec![exif_seg()], icc_segs()].concat()), None));
    }
    v.push(("no jfif".into(), base[..2].iter().chain(&base[4 + u16::from_be_bytes([base[4], base[5]]) as usize..]).copied().collect(), None));
    v.push(("exif+xmp".into(), with(&base, &[exif_seg(), xmp_seg(OLD_XMP)]), None));
    v.push(("exif+xmp+extended".into(), with(&base, &[exif_seg(), xmp_seg(OLD_XMP), ext_xmp_seg(), ext_xmp_seg()]), None));
    v.push(("app13 foreign resources, latin-1 iim".into(), with(&base, &[exif_seg(), xmp_seg(OLD_XMP), irb_app13(true)]), None));
    v.push(("app13 even thumbnail".into(), with(&base, &[exif_seg(), irb_app13(false)]), None));
    v.push(("comment + app5".into(), with(&base, &[exif_seg(), seg(0xFE, b"hello"), seg(0xE5, &[3u8; 99])]), None));
    v.push(("xmp only".into(), with(&base, &[xmp_seg(OLD_XMP)]), None));
    v.push(("two xmp".into(), with(&base, &[exif_seg(), xmp_seg(OLD_XMP), xmp_seg(OLD_XMP)]), Some(Refusal::SeveralXmp)));
    v.push(("xmp before exif".into(), with(&base, &[xmp_seg(OLD_XMP), exif_seg()]), Some(Refusal::ManagedBeforeExif)));
    v.push(("two photoshop blocks".into(), with(&base, &[exif_seg(), irb_app13(true), irb_app13(true)]), Some(Refusal::BadIrb)));
    v.push(("broken photoshop block".into(), with(&base, &[exif_seg(), seg(0xED, &[PS_ID, b"8BIM\x04\x04\0\0\0\0\0\x50abc"].concat())]), Some(Refusal::BadIrb)));
    let mut tail = base.clone();
    tail.extend_from_slice(&[1, 2, 3, 4, 5]);
    v.push(("trailing junk".into(), tail, Some(Refusal::TrailingData)));
    let mut motion = with(&base, &[exif_seg(), xmp_seg("<x:xmpmeta xmlns:GCamera=\"http://ns.google.com/photos/1.0/camera/\" GCamera:MicroVideo=\"1\"/>")]);
    motion.extend((0..5000u32).map(|i| (i % 253) as u8));
    v.push(("motion photo".into(), motion, None));
    v.push(("truncated".into(), base[..base.len() / 2].to_vec(), Some(Refusal::Truncated)));
    v.push(("no end of image".into(), base[..base.len() - 2].to_vec(), Some(Refusal::Truncated)));
    v.push(("length beyond the end".into(), {
        let mut b = with(&base, &[exif_seg()]);
        let at = 2 + 18; // the JFIF segment is 18 bytes with its marker
        b[at + 2] = 0xFF;
        b[at + 3] = 0xF0;
        b
    }, Some(Refusal::Truncated)));
    v.push(("empty".into(), Vec::new(), Some(Refusal::NotJpeg)));
    v.push(("png".into(), b"\x89PNG\r\n\x1a\n....".to_vec(), Some(Refusal::NotJpeg)));
    v.push(("oversized packet".into(), base.clone(), Some(Refusal::TooLarge)));
    v
}

fn all_but_managed(d: &[u8]) -> Vec<u8> {
    let lay = parse(d).unwrap();
    let (x, p) = managed(d, &lay.head);
    let mut cut: Vec<(usize, usize)> = x.iter().chain(p.iter()).map(|s| (s.start, s.end)).collect();
    cut.sort_unstable();
    let (mut out, mut at) = (Vec::new(), 0);
    for (s, e) in cut {
        out.extend_from_slice(&d[at..s]);
        at = e;
    }
    out.extend_from_slice(&d[at..]);
    out
}

#[test]
fn corpus_is_written_or_refused_and_everything_else_stays() {
    let (mut written, mut refused) = (0, 0);
    for (name, file, expect) in corpus() {
        let huge = "x".repeat(MAX_XMP + 1);
        let motion = NEW_XMP.replace("</x:xmpmeta>", "<!--GCamera:MicroVideo--></x:xmpmeta>");
        let xmp = match name.as_str() {
            "oversized packet" => huge.as_str(),
            "motion photo" => motion.as_str(),
            _ => NEW_XMP,
        };
        match (rewrite(&file, xmp, &new_iim()), expect) {
            (Ok(out), None) => {
                written += 1;
                assert_eq!(image_key(&file).unwrap(), image_key(&out).unwrap(), "{name}");
                assert_eq!(all_but_managed(&file), all_but_managed(&out), "{name}: bytes outside the replaced segments");
                let r = read(&out).unwrap();
                assert_eq!(r.xmp.as_deref(), Some(xmp), "{name}");
                assert_eq!(r.iim.as_deref(), Some(&new_iim()[..]), "{name}");
                assert_eq!(r.digest, Some(iim_digest(&iim_encode(&new_iim()).unwrap())), "{name}");
                // a second write of the same state changes nothing at all
                assert_eq!(rewrite(&out, xmp, &new_iim()).unwrap(), out, "{name}: idempotent");
                // the file is still a JPEG that decodes (all but CMYK, which the test decoder does not do)
                if !name.starts_with("cmyk") {
                    let a = image::load_from_memory_with_format(&file, image::ImageFormat::Jpeg).unwrap().to_rgb8();
                    let b = image::load_from_memory_with_format(&out, image::ImageFormat::Jpeg).unwrap().to_rgb8();
                    assert_eq!(a.as_raw(), b.as_raw(), "{name}: pixels");
                }
            }
            (Err(e), Some(want)) => {
                refused += 1;
                assert_eq!(e, want, "{name}");
            }
            (r, e) => panic!("{name}: {:?} but expected {e:?}", r.map(|v| v.len())),
        }
    }
    eprintln!("jpeg_embed corpus: {written} written, {refused} refused");
    assert!(written >= 15 && refused >= 9);
}

#[test]
fn foreign_photoshop_resources_stay_bit_for_bit() {
    let base = encode(Kind::Baseline);
    for odd in [true, false] {
        let f = with(&base, &[exif_seg(), irb_app13(odd)]);
        let out = rewrite(&f, NEW_XMP, &new_iim()).unwrap();
        let (l, lo) = (parse(&f).unwrap(), parse(&out).unwrap());
        let pick = |d: &[u8], l: &Layout| managed(d, &l.head).1[0].payload(d)[PS_ID.len()..].to_vec();
        let (a, b) = (pick(&f, &l), pick(&out, &lo));
        for id in [0x03EDu16, 0x040C] {
            let ra = irb_parse(&a).unwrap().into_iter().find(|r| r.id == id).unwrap().raw.to_vec();
            let rb = irb_parse(&b).unwrap().into_iter().find(|r| r.id == id).unwrap().raw.to_vec();
            assert_eq!(ra, rb, "resource {id:#x}");
        }
        let ids: Vec<u16> = irb_parse(&b).unwrap().iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![0x03ED, IRB_IIM, 0x040C, IRB_DIGEST], "ascending order, digest after the IIM resource");
    }
}

#[test]
fn nothing_to_write_removes_the_iim_and_an_empty_block_goes() {
    let base = encode(Kind::Baseline);
    let only_iim = with(&base, &[exif_seg(), seg(0xED, &[PS_ID, &irb_make(IRB_IIM, &latin1_iim())].concat())]);
    let out = rewrite(&only_iim, NEW_XMP, &[]).unwrap();
    assert_eq!(read(&out).unwrap().iim, None);
    assert!(managed(&out, &parse(&out).unwrap().head).1.is_empty());
    assert_eq!(image_key(&only_iim).unwrap(), image_key(&out).unwrap());
}

/// A Multi-Picture file: the primary image with the index, a second image behind it.
fn mpf_file(big: bool) -> (Vec<u8>, Vec<u8>) {
    let primary = encode(Kind::Baseline);
    let second = encode(Kind::Grey);
    let p32 = |v: u32| if big { v.to_be_bytes() } else { v.to_le_bytes() };
    let p16 = |v: u16| if big { v.to_be_bytes() } else { v.to_le_bytes() };
    let mut tiff: Vec<u8> = if big { b"MM\0*".to_vec() } else { b"II*\0".to_vec() };
    tiff.extend(p32(8));
    tiff.extend(p16(3));
    for (tag, kind, count, val) in [(0xB000u16, 7u16, 4u32, u32::from_le_bytes(*b"0100")), (0xB001, 4, 1, 2), (0xB002, 7, 32, 50)] {
        tiff.extend(p16(tag));
        tiff.extend(p16(kind));
        tiff.extend(p32(count));
        tiff.extend(p32(val));
    }
    tiff.extend(p32(0));
    assert_eq!(tiff.len(), 50);
    let entries_at = tiff.len();
    tiff.extend_from_slice(&[0u8; 32]);
    let mpf_payload_len = MPF_ID.len() + tiff.len();
    // primary = SOI JFIF EXIF MPF rest
    let head_len = 2 + 18 + exif_seg().len();
    let primary_len = primary.len() + exif_seg().len() + 4 + mpf_payload_len;
    let base_at = head_len + 4 + MPF_ID.len();
    let fill = |tiff: &mut Vec<u8>, size0: u32, off1: u32, size1: u32| {
        let e = entries_at;
        tiff[e..e + 4].copy_from_slice(&p32(0x2003_0000));
        tiff[e + 4..e + 8].copy_from_slice(&p32(size0));
        tiff[e + 8..e + 12].copy_from_slice(&p32(0));
        tiff[e + 16..e + 20].copy_from_slice(&p32(0));
        tiff[e + 20..e + 24].copy_from_slice(&p32(size1));
        tiff[e + 24..e + 28].copy_from_slice(&p32(off1));
    };
    fill(&mut tiff, primary_len as u32, (primary_len - base_at) as u32, second.len() as u32);
    let mpf = seg(0xE2, &[MPF_ID, &tiff].concat());
    let mut f = with(&primary, &[exif_seg(), mpf]);
    assert_eq!(f.len(), primary_len);
    f.extend_from_slice(&second);
    (f, second)
}

#[test]
fn multi_picture_index_follows_the_new_bytes() {
    for big in [false, true] {
        let (f, second) = mpf_file(big);
        // new XMP and Photoshop block go before the index (behind EXIF)
        let out = rewrite(&f, NEW_XMP, &new_iim()).unwrap();
        assert!(out.len() > f.len());
        let lay = parse(&out).unwrap();
        let m = find_mpf(&out, &lay).unwrap().expect("index");
        assert_eq!(m.n, 2);
        let start1 = m.base + m.u32(&out, m.offset_at(1)).unwrap() as usize;
        assert_eq!(start1, lay.primary_end, "the second image starts where it did, behind the first");
        assert_eq!(&out[start1..], &second[..], "the second image is untouched");
        assert_eq!(m.u32(&out, m.size_at(0)).unwrap() as usize, lay.primary_end);
        assert_eq!(image_key(&f).unwrap(), image_key(&out).unwrap());
        // a second write with a longer XMP (replaced in place, before the index) follows again
        let longer = NEW_XMP.replace("Rating=\"4\"", "Rating=\"4\" xmp:Label=\"Red label of some length\"");
        let out2 = rewrite(&out, &longer, &new_iim()).unwrap();
        let lay2 = parse(&out2).unwrap();
        let m2 = find_mpf(&out2, &lay2).unwrap().unwrap();
        assert_eq!(m2.base + m2.u32(&out2, m2.offset_at(1)).unwrap() as usize, lay2.primary_end);
        assert_eq!(&out2[lay2.primary_end..], &second[..]);
    }
}

#[test]
fn inconsistent_multi_picture_index_is_refused() {
    let (mut f, _) = mpf_file(false);
    let lay = parse(&f).unwrap();
    let m = find_mpf(&f, &lay).unwrap().unwrap();
    // size of the first image off by one
    let at = m.size_at(0);
    f[at] ^= 1;
    assert_eq!(rewrite(&f, NEW_XMP, &new_iim()), Err(Refusal::MpfOrder));
    let (mut f, _) = mpf_file(false);
    let lay = parse(&f).unwrap();
    let m = find_mpf(&f, &lay).unwrap().unwrap();
    // second image pointing into the middle of nowhere
    let at = m.offset_at(1);
    f[at] = f[at].wrapping_add(5);
    assert_eq!(rewrite(&f, NEW_XMP, &new_iim()), Err(Refusal::MpfOrder));
}

#[test]
fn iim_round_trip_and_digest() {
    let sets = new_iim();
    let b = iim_encode(&sets).unwrap();
    assert_eq!(iim_parse(&b).unwrap(), sets);
    assert_eq!(iim_parse(&[b.clone(), vec![0, 0, 0]].concat()).unwrap(), sets, "zero padding is ignored");
    assert!(iim_parse(&[b.clone(), vec![1, 2, 3]].concat()).is_err());
    assert!(iim_parse(&[0x1C, 2, 5, 0x80, 1, 0]).is_err(), "extended datasets are refused");
    assert_eq!(iim_digest(b""), [0xd4, 0x1d, 0x8c, 0xd9, 0x8f, 0x00, 0xb2, 0x04, 0xe9, 0x80, 0x09, 0x98, 0xec, 0xf8, 0x42, 0x7e]);
    assert!(iim_encode(&[(2, 120, vec![b'a'; 0x8000])]).is_err());
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Seeded damage: bit flips, cut-outs, duplicated and moved ranges, truncation, random bytes inserted. Either the
/// file is refused or what comes out has the same key and reads back what was put in; never a panic.
#[test]
fn random_damage_never_gives_a_different_image() {
    let mut files: Vec<Vec<u8>> = corpus().into_iter().map(|c| c.1).filter(|f| f.len() > 100).collect();
    files.push(mpf_file(false).0);
    files.push(mpf_file(true).0);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut ok, mut refused) = (0usize, 0usize);
    let cases = 12_000;
    for case in 0..cases {
        let mut f = files[rng.below(files.len())].clone();
        for _ in 0..1 + rng.below(3) {
            let n = f.len().max(1);
            match rng.below(6) {
                0 => {
                    let i = rng.below(n);
                    if i < f.len() {
                        f[i] ^= 1 << rng.below(8);
                    }
                }
                1 => {
                    // damage in the header part, where the structure is
                    let i = rng.below(n.min(900));
                    if i < f.len() {
                        f[i] = rng.next() as u8;
                    }
                }
                2 => {
                    let (a, b) = (rng.below(n), rng.below(n));
                    let (a, b) = (a.min(b), a.max(b).min(a + 400));
                    f.drain(a..b.min(f.len()));
                }
                3 => {
                    let (a, b) = (rng.below(n), rng.below(n));
                    let (a, b) = (a.min(b), a.max(b).min(a + 300));
                    let piece = f[a..b.min(f.len())].to_vec();
                    let at = rng.below(f.len() + 1);
                    f.splice(at..at, piece);
                }
                4 => {
                    let cut = rng.below(n);
                    f.truncate(cut);
                }
                _ => {
                    let at = rng.below(f.len() + 1);
                    let junk: Vec<u8> = (0..1 + rng.below(8)).map(|_| rng.next() as u8).collect();
                    f.splice(at..at, junk);
                }
            }
        }
        match rewrite(&f, NEW_XMP, &new_iim()) {
            Err(_) => refused += 1,
            Ok(out) => {
                ok += 1;
                assert_eq!(image_key(&f).unwrap(), image_key(&out).unwrap(), "case {case}");
                assert_eq!(read(&out).unwrap().xmp.as_deref(), Some(NEW_XMP), "case {case}");
            }
        }
    }
    eprintln!("jpeg_embed fuzz: {cases} cases, {ok} written, {refused} refused");
    assert!(ok > 500 && refused > 500, "the damage should give both outcomes ({ok}/{refused})");
}

#[test]
fn a_file_with_a_content_credential_is_refused() {
    let base = encode(Kind::Baseline);
    // APP11 JUMBF box of a C2PA manifest: "JP", box instance, sequence, then the `jumb` box
    let mut jumbf = b"JP\x00\x01\x00\x00\x00\x01".to_vec();
    jumbf.extend_from_slice(&[0, 0, 0, 40]);
    jumbf.extend_from_slice(b"jumb");
    jumbf.extend_from_slice(b"c2pa manifest bytes ................");
    let signed = with(&base, &[exif_seg(), seg(0xEB, &jumbf)]);
    assert_eq!(rewrite(&signed, NEW_XMP, &new_iim()), Err(Refusal::Signed));
    assert_eq!(Refusal::Signed.word(), "signiert");
    // reading is fine, only a rewrite is refused
    assert!(read(&signed).is_ok());
    // another APP11 (not JUMBF) does not count
    let other = with(&base, &[exif_seg(), seg(0xEB, b"some vendor data")]);
    assert!(rewrite(&other, NEW_XMP, &new_iim()).is_ok());
}

#[test]
fn a_packet_behind_the_first_scan_is_refused() {
    let base = encode(Kind::Baseline);
    // an XMP segment between the scan data and the end of the image
    let end = base.len() - 2;
    let mut late = base[..end].to_vec();
    late.extend(xmp_seg(OLD_XMP));
    late.extend_from_slice(&base[end..]);
    assert_eq!(rewrite(&late, NEW_XMP, &new_iim()), Err(Refusal::SeveralXmp));
}

#[test]
fn a_multi_picture_file_with_unknown_data_behind_the_images_is_refused() {
    let (mut f, _) = mpf_file(false);
    assert!(rewrite(&f, NEW_XMP, &new_iim()).is_ok());
    // zero padding is nothing
    let mut padded = f.clone();
    padded.extend_from_slice(&[0u8; 7]);
    assert!(rewrite(&padded, NEW_XMP, &new_iim()).is_ok());
    // data the index says nothing about is not accepted
    f.extend_from_slice(b"unknown vendor trailer");
    assert_eq!(rewrite(&f, NEW_XMP, &new_iim()), Err(Refusal::TrailingData));
}

#[test]
fn an_iptc_block_that_stays_keeps_its_digest() {
    let base = encode(Kind::Baseline);
    let sets = new_iim();
    let block = iim_encode(&sets).unwrap();
    // a Photoshop block with an IPTC block and a digest that is NOT the md5 of it (another program changed the block later)
    let mut res = irb_make(IRB_IIM, &block);
    res.extend(irb_make(IRB_DIGEST, &[7u8; 16]));
    let f = with(&base, &[exif_seg(), seg(0xED, &[PS_ID, &res].concat())]);
    let out = rewrite(&f, NEW_XMP, &sets).unwrap();
    assert_eq!(read(&out).unwrap().digest, Some([7u8; 16]), "unchanged block: digest untouched");
    // a changed block gets the digest of the new one
    let mut other = sets.clone();
    other.push((2, 40, b"x".to_vec()));
    let out = rewrite(&f, NEW_XMP, &other).unwrap();
    assert_eq!(read(&out).unwrap().digest, Some(iim_digest(&iim_encode(&other).unwrap())));
    // a block without any digest stays without when it stays
    let f = with(&base, &[exif_seg(), seg(0xED, &[PS_ID, &irb_make(IRB_IIM, &block)].concat())]);
    assert_eq!(read(&rewrite(&f, NEW_XMP, &sets).unwrap()).unwrap().digest, None);
}

#[test]
fn the_header_alone_gives_the_embedded_blocks() {
    let base = encode(Kind::Baseline);
    let f = with(&base, &[exif_seg(), xmp_seg(NEW_XMP), seg(0xED, &[PS_ID, &irb_make(IRB_IIM, &iim_encode(&new_iim()).unwrap())].concat())]);
    let full = read(&f).unwrap();
    let lay = parse(&f).unwrap();
    let sos = lay.head.last().unwrap().end;
    // enough bytes to reach the scan: the same blocks; fewer: "read more"
    assert_eq!(read_head(&f[..sos + 2], false).unwrap(), Some(full.clone()));
    assert_eq!(read_head(&f[..sos - 3], false).unwrap(), None);
    assert_eq!(read_head(&f[..sos - 3], true), Err(Refusal::Truncated));
    assert_eq!(read_head(&f[..2], false).unwrap(), None);
    assert_eq!(read_head(b"\x89PNG....", true), Err(Refusal::NotJpeg));
}
