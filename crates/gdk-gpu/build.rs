use std::{env, path::PathBuf, process::Command};

// Only a build with MACBOX_HELPER_DXC set runs the compiler. CI never sets it,
// so the DXC path is not built or tested there: it is checked by hand with the
// ignored test `hardware_uses_precompiled_clamp` (see docs/macos.md).
fn main() {
    println!("cargo:rustc-check-cfg=cfg(macbox_dxc_clamp)");
    println!("cargo:rustc-check-cfg=cfg(macbox_dxc_metal)");
    println!("cargo:rerun-if-env-changed=MACBOX_HELPER_DXC");
    println!("cargo:rerun-if-env-changed=DXC_EXE");
    println!("cargo:rerun-if-changed=src/indirect-clamp.hlsl");
    println!("cargo:rerun-if-changed=shaders/replace");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let helper = env::var_os("MACBOX_HELPER_DXC").map(PathBuf::from).filter(|_| windows);
    replacements(helper.as_deref(), &out_dir);
    let Some(compiler) = helper else {
        return;
    };
    if compiler.is_file() {
        println!("cargo:rerun-if-changed={}", compiler.display());
    }
    if let Some(exe) = env::var_os("DXC_EXE") {
        println!("cargo:rerun-if-changed={}", PathBuf::from(exe).display());
    }
    let compile = |profile: &str, entry: &str, src: &std::path::Path, dst: &str| {
        let status = Command::new(&compiler)
            .args(["-T", profile, "-E", entry, "-Fo"])
            .arg(out_dir.join(dst))
            .arg(src)
            .status()
            .expect("start the configured DXC compiler");
        assert!(status.success(), "DXC failed for {} ({entry})", src.display());
    };
    for (src, dst) in [
        ("src/metal/binding-test.hlsl", "metal-binding.dxil"),
        ("src/metal/pages-test.hlsl", "metal-pages.dxil"),
        ("src/metal/typed-test.hlsl", "metal-typed.dxil"),
        ("src/metal/kind-test.hlsl", "metal-kind.dxil"),
        ("src/metal/oob-write-test.hlsl", "metal-oob-write.dxil"),
        ("src/metal/bounds-test.hlsl", "metal-bounds.dxil"),
        ("src/metal/root-view-test.hlsl", "metal-root-view.dxil"),
        ("src/metal/count-test.hlsl", "metal-count.dxil"),
        ("src/metal/indirect-producer-test.hlsl", "metal-indirect-producer.dxil"),
        ("src/metal/rayquery-test.hlsl", "metal-rayquery.dxil"),
    ] {
        println!("cargo:rerun-if-changed={src}");
        compile("cs_6_6", "main", std::path::Path::new(src), dst);
    }
    let bare_source = out_dir.join("binding-test-bare.hlsl");
    let source = std::fs::read_to_string("src/metal/binding-test.hlsl").expect("read binding-test.hlsl");
    std::fs::write(&bare_source, format!("#define BARE 1\n{source}")).expect("write binding-test-bare.hlsl");
    compile("cs_6_6", "main", &bare_source, "metal-binding-bare.dxil");
    println!("cargo:rerun-if-changed=src/metal/draw-test.hlsl");
    for (profile, entry, dst) in [
        ("vs_6_6", "vs_main", "metal-draw-vs.dxil"),
        ("ps_6_6", "ps_main", "metal-draw-ps.dxil"),
        ("ms_6_6", "ms_main", "metal-draw-ms.dxil"),
        ("vs_6_6", "vs_rect", "metal-draw-rect.dxil"),
        ("ps_6_6", "ps_dual", "metal-draw-dual.dxil"),
        ("vs_6_6", "vs_input", "metal-draw-input.dxil"),
    ] {
        compile(profile, entry, std::path::Path::new("src/metal/draw-test.hlsl"), dst);
    }
    println!("cargo:rustc-cfg=macbox_dxc_metal");
    compile("cs_6_0", "main", std::path::Path::new("src/indirect-clamp.hlsl"), "indirect-clamp.dxil");
    println!("cargo:rustc-cfg=macbox_dxc_clamp");
}

/// The replacement shaders (`shaders/replace/<hash>.<stage>.hlsl`, see its
/// README), compiled with the helper DXC into `OUT_DIR/replace/`, and
/// `OUT_DIR/replacements.rs` listing them for `shader_replace` (empty
/// without a compiler: then only `MACBOX_SHADER_REPLACE=<folder>` gives
/// replacements).
fn replacements(compiler: Option<&std::path::Path>, out_dir: &std::path::Path) {
    let mut entries = String::new();
    if let Some(compiler) = compiler {
        let dir = out_dir.join("replace");
        std::fs::create_dir_all(&dir).expect("create OUT_DIR/replace");
        let mut sources: Vec<PathBuf> = std::fs::read_dir("shaders/replace")
            .expect("read shaders/replace")
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "hlsl"))
            .collect();
        sources.sort();
        for src in sources {
            println!("cargo:rerun-if-changed={}", src.display());
            let name = src.file_stem().and_then(|s| s.to_str()).expect("a file name");
            let (hash, stage) = name.split_once('.').expect("<hash>.<stage>.hlsl");
            let profile = match stage {
                "compute" => "cs_6_6",
                "pixel" => "ps_6_6",
                "vertex" => "vs_6_6",
                "mesh" => "ms_6_6",
                other => panic!("{}: unknown stage {other}", src.display()),
            };
            let dst = dir.join(format!("{name}.dxil"));
            let status = Command::new(compiler)
                .args(["-T", profile, "-E", "main", "-Fo"])
                .arg(&dst)
                .arg(&src)
                .status()
                .expect("start the configured DXC compiler");
            assert!(status.success(), "DXC failed for {}", src.display());
            entries.push_str(&format!("    ({hash:?}, {stage:?}, include_bytes!({:?})),\n", dst.display().to_string()));
        }
    }
    std::fs::write(
        out_dir.join("replacements.rs"),
        format!("/// Built-in replacements: (hash, stage, DXIL).\npub(crate) static BUILT: &[(&str, &str, &[u8])] = &[\n{entries}];\n"),
    )
    .expect("write replacements.rs");
}
