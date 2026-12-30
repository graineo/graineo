//! The store of compiled shaders in the patched Direct3D 12 backend, tested on every system: the file has no Windows part.
//! Own test binary: its folder is process-wide.

#[path = "../../../third_party/wgpu-hal/src/dx12/shader_store.rs"]
#[allow(dead_code)]
mod shader_store;

use std::time::Duration;

#[test]
fn keeps_what_was_compiled_and_nothing_damaged() {
    let dir = std::env::temp_dir().join(format!("graineo-shader-store-{}", std::process::id()));
    shader_store::set_shader_store(dir.clone());
    let a = shader_store::file("source", "main", "cs_5_1", 1).unwrap();
    let others = [("source2", "main", "cs_5_1", 1), ("source", "main2", "cs_5_1", 1), ("source", "main", "cs_5_0", 1), ("source", "main", "cs_5_1", 2)];
    assert!(others.iter().all(|&(s, e, t, f)| shader_store::file(s, e, t, f).unwrap() != a), "another shader in the same file");
    assert!(shader_store::read(&a).is_none(), "nothing stored yet");
    let code = b"DXBC and the rest of the shader".to_vec();
    shader_store::write(&a, &code);
    assert_eq!(shader_store::read(&a).unwrap(), code);
    let whole = std::fs::read(&a).unwrap();
    for damaged in [&whole[..whole.len() - 3], &whole[1..], &[][..]] {
        std::fs::write(&a, damaged).unwrap();
        assert!(shader_store::read(&a).is_none(), "a damaged file was used");
    }
    let mut flipped = whole.clone();
    flipped[9] ^= 1;
    std::fs::write(&a, flipped).unwrap();
    assert!(shader_store::read(&a).is_none(), "a changed file was used");
    shader_store::write(&a, &code);
    assert_eq!(shader_store::read(&a).unwrap(), code, "written anew after the damage");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "a file written halfway stayed behind");
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(shader_store::with_loops_kept("x\nwhile(true) {\n"), "x\n[loop] while(true) {\n");
}

#[test]
fn the_end_waits_for_the_pipeline_being_made() {
    let making = shader_store::Making::start().unwrap();
    assert!(!shader_store::finish_pipelines(Duration::from_millis(20)), "ended while the driver was at work");
    assert!(shader_store::closing() && shader_store::Making::start().is_none(), "a pipeline begins although the program ends");
    drop(making);
    assert!(shader_store::finish_pipelines(Duration::from_millis(20)));
}
