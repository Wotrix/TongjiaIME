use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path) = env::var("PATH") {
        for dir in env::split_paths(&path) {
            let cand = dir.join("rc.exe");
            if cand.exists() {
                return Some(cand);
            }
        }
    }
    let sdk_roots = [
        PathBuf::from(r"E:\Windows Kits\10\bin"),
        PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"),
        PathBuf::from(r"D:\Windows Kits\10\bin"),
    ];
    for root in sdk_roots {
        if let Ok(entries) = std::fs::read_dir(&root) {
            let mut versions: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|x| x.path()))
                .filter(|p| p.is_dir())
                .collect();
            versions.sort();
            for ver in versions.into_iter().rev() {
                let cand = ver.join("x64").join("rc.exe");
                if cand.exists() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

#[path = "../windows_version.rs"]
mod windows_version;

fn main() {
    println!("cargo:rerun-if-changed=res/tj_win_tsf.rc");
    println!("cargo:rerun-if-changed=res/tongjia_logo.ico");
    println!("cargo:rerun-if-changed=res/mode_zh.ico");
    println!("cargo:rerun-if-changed=res/mode_zh_trad.ico");
    println!("cargo:rerun-if-changed=res/mode_en.ico");
    println!("cargo:rerun-if-changed=res/mode_caps.ico");
    println!("cargo:rerun-if-changed=res/mode_zh_dark.ico");
    println!("cargo:rerun-if-changed=res/mode_zh_trad_dark.ico");
    println!("cargo:rerun-if-changed=res/mode_en_dark.ico");
    println!("cargo:rerun-if-changed=res/mode_caps_dark.ico");

    let rc = find_rc_exe().expect("cannot find Windows SDK rc.exe to embed brand icons");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let res_path = out_dir.join("tj_win_tsf.res");
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let rc_file = manifest_dir.join("res").join("tj_win_tsf.rc");

    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/c65001")
        .arg("/fo")
        .arg(&res_path)
        .arg(windows_version::render(&rc_file, &out_dir))
        .current_dir(Path::new(&manifest_dir).join("res"))
        .status()
        .expect("failed to execute rc.exe");
    assert!(status.success(), "rc.exe failed with {:?}", status);
    println!("cargo:rustc-link-arg={}", res_path.display());
}
