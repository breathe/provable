//! Compiles the programs that run in the kernel (`bpf/collector.bpf.c`) to a BPF object,
//! which the collector carries and loads. For any system but Linux there is nothing to do.
//!
//! The compiler is clang, named by `PROVABLE_BPF_CLANG` (a clang that is not wrapped for the
//! machine's own target: the object is for the kernel's virtual machine). The folders that
//! hold the kernel's and libbpf's headers are given in `PROVABLE_BPF_INCLUDE`, with `:`
//! between. provable's package and its development shell set both.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    for read in ["bpf/collector.bpf.c", "bpf/collector.h"] {
        println!("cargo:rerun-if-changed={read}");
    }
    for read in ["PROVABLE_BPF_CLANG", "PROVABLE_BPF_INCLUDE"] {
        println!("cargo:rerun-if-env-changed={read}");
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    let machine = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "-D__TARGET_ARCH_x86",
        Ok("aarch64") => "-D__TARGET_ARCH_arm64",
        other => panic!("the collector is not built for {other:?}"),
    };
    let clang = env::var("PROVABLE_BPF_CLANG").unwrap_or_else(|_| "clang".into());
    let object = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("collector.bpf.o");
    let mut compile = Command::new(&clang);
    // `-g` is for the kernel's type information, which the programs find a structure's fields
    // by; the folder it was compiled in is no part of the object.
    compile.args(["-target", "bpf", "-O2", "-g", "-Wall", "-Werror", machine, "-Ibpf"]);
    let here = env::current_dir().expect("cargo runs this in the crate's folder");
    compile.arg(format!("-ffile-prefix-map={}=.", here.display()));
    for folder in env::var("PROVABLE_BPF_INCLUDE").unwrap_or_default().split(':') {
        if !folder.is_empty() {
            compile.arg(format!("-I{folder}"));
        }
    }
    compile.args(["-c", "bpf/collector.bpf.c", "-o"]).arg(&object);
    let status = compile
        .status()
        .unwrap_or_else(|error| panic!("{clang} could not be started (PROVABLE_BPF_CLANG names it): {error}"));
    assert!(
        status.success(),
        "{clang} did not compile bpf/collector.bpf.c ({status})"
    );
}
