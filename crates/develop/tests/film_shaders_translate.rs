//! Every shader of the film simulation translates for Direct3D 12 (HLSL), Vulkan (SPIR-V) and Metal: a shader that only
//! one of them refuses would otherwise put the whole film chain on the processor there.

#[test]
fn film_shaders_validate_and_translate() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/spektrafilm-rs/crates/spektrafilm-shaders/wgsl");
    let mut names = Vec::new();
    let own = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/film/on_card.wgsl");
    for path in std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).chain([own]) {
        if path.extension().is_none_or(|e| e != "wgsl") {
            continue;
        }
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let src = std::fs::read_to_string(&path).unwrap();
        let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&src)));
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let mut hlsl = String::new();
        let opts = naga::back::hlsl::Options { shader_model: naga::back::hlsl::ShaderModel::V5_1, ..Default::default() };
        naga::back::hlsl::Writer::new(&mut hlsl, &opts, &Default::default()).write(&module, &info, None).unwrap_or_else(|e| panic!("{name} HLSL: {e:?}"));
        naga::back::spv::write_vec(&module, &info, &Default::default(), None).unwrap_or_else(|e| panic!("{name} SPIR-V: {e:?}"));
        naga::back::msl::write_string(&module, &info, &Default::default(), &Default::default()).unwrap_or_else(|e| panic!("{name} MSL: {e:?}"));
        names.push(name);
    }
    for expected in ["gaussian_sum_h", "gaussian_sum_v", "upsample_add", "on_card"] {
        assert!(names.iter().any(|n| n == expected), "{expected} not checked");
    }
}
