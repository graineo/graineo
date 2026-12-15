//! Sidecars written by other programs (Lightroom/Camera Raw, Capture One, DxO PhotoLab, Nikon …).
//!
//! Decision of the user (13.12.2026): such a file stays untouched; graineo adds or updates only its own fields
//! (`graineo:` namespace) unless the setting "Fremde Begleitdateien anpassen" (`writeForeignSidecars`, default off)
//! allows the previous behaviour (graineo also writes rating, label, keywords and texts into it).
//!
//! Who wrote a file ([`owner`]), from its content, never from `xmp:CreatorTool` alone (programs copy it along):
//! 1. A packet that graineo created (`x:xmptk="graineo"`) is graineo's, even with Camera Raw settings in it (the
//!    option "also as Camera Raw settings" writes `crs:` into graineo's own file).
//! 2. Markers of another program (namespaces of Camera Raw, Capture One, DxO, Nikon) → foreign.
//! 3. Without the graineo namespace, or with graineo's guest mark ([`GUEST`], set when graineo added its own fields to
//!    such a file) → foreign (any other program, e.g. the plain `xmp:`/`dc:` packets of Capture One).
//! 4. Otherwise (graineo namespace, nothing foreign) → graineo's (written by an older graineo).

use crate::foreign_label_map::Program;

/// Who wrote a sidecar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Graineo,
    /// another program; the program when its marker says so, else [`Program::Xmp`]
    Foreign(Program),
}

/// Namespace URIs (prefix-independent) that mark another program, with the program they stand for.
const MARKERS: &[(&str, Program)] = &[
    ("http://ns.adobe.com/camera-raw-settings/1.0/", Program::Lightroom),
    ("http://www.phaseone.com/", Program::CaptureOne),
    ("http://ns.phaseone.com/", Program::CaptureOne),
    ("captureone", Program::CaptureOne),
    ("http://ns.dxo.com/", Program::DxO),
    ("http://www.dxo.com/", Program::DxO),
    ("http://ns.nikon.com/", Program::Nikon),
];

/// Attribute graineo puts into a sidecar of another program next to its own fields
/// ([`crate::xmp::insert_own_only`]): the file stays the other program's even though graineo's namespace is in it now.
pub const GUEST: &str = "graineo:Guest";

/// Who wrote the sidecar text (rules in the module head).
pub fn owner(text: &str) -> Owner {
    let created_by_graineo = text.contains("x:xmptk=\"graineo\"") || text.contains("x:xmptk='graineo'");
    if created_by_graineo {
        return Owner::Graineo;
    }
    let lower = text.to_lowercase();
    // (the Lightroom namespace alone is no marker: graineo writes `lr:hierarchicalSubject` itself)
    let marker = MARKERS.iter().find(|(uri, _)| lower.contains(uri)).map(|(_, p)| *p);
    if let Some(p) = marker {
        return Owner::Foreign(p);
    }
    if !text.contains(crate::xmp::NS) || text.contains(&format!("{GUEST}=")) {
        let lightroom = lower.contains("http://ns.adobe.com/lightroom/1.0/") && lower.contains("adobe xmp core");
        return Owner::Foreign(if lightroom { Program::Lightroom } else { Program::Xmp });
    }
    Owner::Graineo
}

/// Must graineo keep the foreign fields of this sidecar text? `allow_foreign`: the setting `writeForeignSidecars`.
pub fn keep_foreign(text: &str, allow_foreign: bool) -> bool {
    !allow_foreign && matches!(owner(text), Owner::Foreign(_))
}

// ─────────────────────────────────────────────── setting "Fremde Begleitdateien anpassen"

/// Settings key.
pub const SETTING: &str = "writeForeignSidecars";

/// May graineo change the fields of other programs in their sidecars? Setting `writeForeignSidecars` (default off).
pub fn write_foreign() -> bool {
    crate::settings::value(SETTING).as_bool() == Some(true)
}

/// Switch the setting `writeForeignSidecars`.
pub fn set_write_foreign(on: bool) -> Result<(), String> {
    crate::settings::set_checked(SETTING, serde_json::Value::Bool(on)).map_err(|e| e.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Folder of the synthetic foreign-format fixtures (not in the repository): `GRAINEO_FOREIGN_FIXTURES=<…/out>`.
    pub(crate) fn fixtures() -> Option<std::path::PathBuf> {
        std::env::var_os("GRAINEO_FOREIGN_FIXTURES").map(std::path::PathBuf::from).filter(|d| d.is_dir())
    }

    /// Synthetic packet in the style of Capture One (plain XMP namespaces, label as text, no graineo namespace).
    pub(crate) const C1_STYLE: &str = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/"
    xmp:Rating="4" xmp:Label="Pink" photoshop:Urgency="6"
    xmp:CreatorTool="synthetic test packet">
   <dc:subject><rdf:Bag><rdf:li>Regen</rdf:li><rdf:li>Garten</rdf:li></rdf:Bag></dc:subject>
   <lr:hierarchicalSubject><rdf:Bag><rdf:li>Natur|Wasser|Regen</rdf:li><rdf:li>Ort|Garten</rdf:li></rdf:Bag></lr:hierarchicalSubject>
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Fremder Titel</rdf:li></rdf:Alt></dc:title>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>
"#;

    #[test]
    fn graineo_packets() {
        let own = crate::xmp::insert_into(&crate::xmp::new_file(), &crate::xmp::Values { stars: 3, ..Default::default() }).unwrap();
        assert_eq!(owner(&own), Owner::Graineo);
        // own packet with Camera Raw settings (option) stays ours
        let with_crs = own.replace("<rdf:Description rdf:about=\"\"", "<rdf:Description rdf:about=\"\" xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\" crs:Exposure2012=\"+0.50\"");
        assert_eq!(owner(&with_crs), Owner::Graineo);
        // older graineo packet without the xmptk mark but with the namespace
        let older = format!("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF><rdf:Description rdf:about=\"\" xmlns:graineo=\"{}\" graineo:Flag=\"1\"/></rdf:RDF></x:xmpmeta>", crate::xmp::NS);
        assert_eq!(owner(&older), Owner::Graineo);
    }

    #[test]
    fn foreign_packets() {
        let lr = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"Adobe XMP Core 7.0\"><rdf:RDF><rdf:Description xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\" crs:Exposure2012=\"0\"/></rdf:RDF></x:xmpmeta>";
        assert_eq!(owner(lr), Owner::Foreign(Program::Lightroom));
        // graineo wrote into a Lightroom file before: still Lightroom's
        let mixed = lr.replace("crs:Exposure2012", &format!("xmlns:graineo=\"{}\" graineo:Flag=\"1\" crs:Exposure2012", crate::xmp::NS));
        assert_eq!(owner(&mixed), Owner::Foreign(Program::Lightroom));
        let dxo = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF><rdf:Description xmlns:dxo=\"http://ns.dxo.com/PhotoLab/1.0/\"/></rdf:RDF></x:xmpmeta>";
        assert_eq!(owner(dxo), Owner::Foreign(Program::DxO));
        // CreatorTool alone decides nothing
        let tool = format!("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF><rdf:Description xmlns:graineo=\"{}\" xmp:CreatorTool=\"Capture One\"/></rdf:RDF></x:xmpmeta>", crate::xmp::NS);
        assert_eq!(owner(&tool), Owner::Graineo);
    }

    #[test]
    fn fixtures_are_foreign() {
        assert_eq!(owner(C1_STYLE), Owner::Foreign(Program::Xmp));
        let Some(dir) = fixtures() else {
            eprintln!("GRAINEO_FOREIGN_FIXTURES not set: fixture files skipped");
            return;
        };
        for f in ["c1-xmp/attr/P1000001.xmp", "c1-xmp/elem/P1000002.xmp", "c1-xmp/ext/P1000003.NEF.xmp", "dxo/DSC_0001.xmp"] {
            let t = std::fs::read_to_string(dir.join(f)).unwrap();
            assert!(matches!(owner(&t), Owner::Foreign(_)), "{f}");
            assert!(keep_foreign(&t, false), "{f}");
            assert!(!keep_foreign(&t, true), "{f}");
        }
    }

    /// Every line of `a` that is not a `graineo:` line is in `b` unchanged and in the same order, and `b` adds only
    /// `graineo:` lines.
    fn only_graineo_added(a: &str, b: &str) {
        // the end of the description's opening tag (`>`) moves behind our attributes
        let foreign = |t: &str| t.lines().filter(|l| !l.contains("graineo")).map(|l| l.trim().trim_end_matches('>').to_string()).collect::<Vec<_>>();
        assert_eq!(foreign(a), foreign(b), "foreign lines unchanged");
        assert!(b.lines().filter(|l| l.contains("graineo")).count() > 0);
    }

    fn values() -> crate::xmp::Values {
        crate::xmp::Values {
            stars: 1,
            flag: 1,
            label: 3,
            keywords: vec!["Neu|Wort".into()],
            title: Some("Eigener Titel".into()),
            copies_json: Some("[{\"name\":\"Kopie 1\"}]".into()),
            rating_time: Some(1),
            ..Default::default()
        }
    }

    #[test]
    fn writer_keeps_foreign_fields() {
        let w = values();
        let t = crate::xmp::merge(C1_STYLE, &w, true).unwrap();
        only_graineo_added(C1_STYLE, &t);
        // what other programs read stays theirs
        let r = crate::xmp::read_text(&t).unwrap();
        assert_eq!((r.stars, r.label_text.as_deref(), r.flag), (4, Some("Pink"), 1));
        assert_eq!(r.keywords, vec!["Natur|Wasser|Regen".to_string(), "Ort|Garten".to_string()]);
        assert_eq!(r.title.as_deref(), Some("Fremder Titel"));
        assert!(r.copies_json.is_some());
        assert!(!t.contains("graineo:RatingTime"), "no time claims the foreign rating");
        // writing again changes nothing more
        assert_eq!(crate::xmp::merge(&t, &w, true).unwrap(), t);
        // element form (Capture-One-style) and a self-closing description
        let elem = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF><rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\">\n <xmp:Rating>2</xmp:Rating>\n <xmp:Label>Rosa</xmp:Label>\n</rdf:Description></rdf:RDF></x:xmpmeta>";
        let t = crate::xmp::merge(elem, &w, true).unwrap();
        only_graineo_added(elem, &t);
        let closed = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF><rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Label=\"Orange\"/></rdf:RDF></x:xmpmeta>";
        let t = crate::xmp::merge(closed, &w, true).unwrap();
        assert!(t.contains("xmp:Label=\"Orange\"") && t.contains("graineo:Flag=\"1\"") && t.contains("</rdf:Description>"));
        assert_eq!(crate::xmp::read_text(&t).unwrap().label_text.as_deref(), Some("Orange"));
    }

    #[test]
    fn writer_with_the_setting_on_changes_foreign_fields() {
        let w = values();
        let t = crate::xmp::merge(C1_STYLE, &w, keep_foreign(C1_STYLE, true)).unwrap();
        let r = crate::xmp::read_text(&t).unwrap();
        assert_eq!((r.stars, r.label), (1, 3));
        assert_eq!(r.keywords, vec!["Neu|Wort".to_string()]);
        assert_eq!(r.title.as_deref(), Some("Eigener Titel"));
        // own sidecars: always the full write, whatever the setting
        let own = crate::xmp::insert_into(&crate::xmp::new_file(), &crate::xmp::Values { stars: 5, ..Default::default() }).unwrap();
        assert!(!keep_foreign(&own, false));
        assert_eq!(crate::xmp::read_text(&crate::xmp::merge(&own, &w, keep_foreign(&own, false)).unwrap()).unwrap().stars, 1);
    }

    #[test]
    fn write_library_on_disk() {
        let d = std::env::temp_dir().join(format!("graineo-foreign-sidecar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("P1.xmp");
        std::fs::write(&p, C1_STYLE).unwrap();
        crate::xmp::write_library(&p, &values()).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        only_graineo_added(C1_STYLE, &t);
        // our namespace is in the file now: it stays the other program's at every further write
        assert!(matches!(owner(&t), Owner::Foreign(_)));
        let mut later = values();
        later.flag = -1;
        crate::xmp::write_library(&p, &later).unwrap();
        let again = std::fs::read_to_string(&p).unwrap();
        only_graineo_added(C1_STYLE, &again);
        assert_eq!(crate::xmp::read_text(&again).unwrap().stars, 4);
        // a photo only viewed: its sidecar is its store, written as before
        crate::xmp::write(&p, &values()).unwrap();
        assert_eq!(crate::xmp::read_text(&std::fs::read_to_string(&p).unwrap()).unwrap().stars, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn reading_keeps_the_raw_label() {
        let r = crate::xmp::read_text(C1_STYLE).unwrap();
        assert_eq!((r.label, r.label_unmapped, r.label_text.as_deref()), (0, true, Some("Pink")));
        assert_eq!(r.label_over(5), 5, "an earlier label stays");
        let red = crate::xmp::read_text(&C1_STYLE.replace("\"Pink\"", "\"Red\"")).unwrap();
        assert_eq!((red.label, red.label_unmapped, red.label_over(5)), (1, false, 1));
        let none = crate::xmp::read_text(&C1_STYLE.replace(" xmp:Label=\"Pink\"", "")).unwrap();
        assert_eq!((none.label_text, none.label_unmapped), (None, false));
        if let Some(dir) = fixtures() {
            for (f, want) in [("c1-xmp/attr/P1000001.xmp", "Orange"), ("c1-xmp/elem/P1000002.xmp", "Rosa"), ("dxo/DSC_0001.xmp", "Orange")] {
                let r = crate::xmp::read_text(&std::fs::read_to_string(dir.join(f)).unwrap()).unwrap();
                assert_eq!((r.label_text.as_deref(), r.label_unmapped), (Some(want), true), "{f}");
                let text = std::fs::read_to_string(dir.join(f)).unwrap();
                only_graineo_added(&text, &crate::xmp::merge(&text, &values(), true).unwrap());
            }
        }
    }
}
