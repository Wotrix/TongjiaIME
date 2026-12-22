//! Rust crate version is the single source for Windows version resources.
use std::{env, fs, path::{Path, PathBuf}};

pub fn render(template: &Path, output: &Path) -> PathBuf {
    println!("cargo:rerun-if-changed=../windows_version.rs");
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let mut parts = ["MAJOR", "MINOR", "PATCH"].map(|key| {
        env::var(format!("CARGO_PKG_VERSION_{key}")).unwrap().parse::<u16>().unwrap().to_string()
    }).to_vec();
    let pre = env::var("CARGO_PKG_VERSION_PRE").unwrap();
    let revision = if pre.is_empty() {
        u16::MAX
    } else {
        let (channel, serial) = pre.split_once('.').expect("use beta.N or rc.N");
        let n = serial.parse::<u16>().unwrap();
        assert!((1..=29999).contains(&n));
        match channel {
            "beta" => n,
            "rc" => 30000 + n,
            _ => panic!("unknown prerelease channel"),
        }
    };
    parts.push(revision.to_string());
    let source = fs::read_to_string(template).unwrap()
        .replace("@NUMERIC_VERSION@", &parts.join(","))
        .replace("@DISPLAY_VERSION@", &version);
    let path = output.join("versioned.rc");
    fs::write(&path, source).unwrap();
    path
}
