//! Compiles the shaders of the load with Windows' own compiler
//! (`d3dcompiler_47.dll`) into the build's output folder, from where the
//! program includes them. A warning of the compiler is an error.

use std::ffi::CString;
use std::path::Path;
use std::{env, fs, slice};

use windows::core::PCSTR;
use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCompile, D3DCOMPILE_IEEE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3,
    D3DCOMPILE_WARNINGS_ARE_ERRORS,
};
use windows::Win32::Graphics::Direct3D::ID3DBlob;

/// The file all shaders share, put in front of each.
const COMMON: &str = "shaders/common.hlsl";

/// Each shader: its source, its entry point and the file it is compiled to.
const SHADERS: [(&str, &str, &str); 4] = [
    ("shaders/integers.hlsl", "work", "integers.cso"),
    ("shaders/floats.hlsl", "work", "floats.cso"),
    ("shaders/memory.hlsl", "write", "memory_write.cso"),
    ("shaders/memory.hlsl", "check", "memory_check.cso"),
];

/// The bytes a blob holds.
fn bytes(blob: &ID3DBlob) -> Vec<u8> {
    // SAFETY: the blob owns `GetBufferSize` bytes at `GetBufferPointer` for
    // as long as it lives, and they are copied before this returns.
    unsafe {
        slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()).to_vec()
    }
}

fn compile(name: &str, source: &str, entry: &str) -> Vec<u8> {
    let c_name = CString::new(name).expect("a shader's name has no zero byte");
    let c_entry = CString::new(entry).expect("an entry point has no zero byte");
    let mut code: Option<ID3DBlob> = None;
    let mut said: Option<ID3DBlob> = None;
    // SAFETY: every pointer is to a live value of the length given, and the
    // strings end in a zero byte.
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR(c_name.as_ptr().cast()),
            None,
            None,
            PCSTR(c_entry.as_ptr().cast()),
            windows::core::s!("cs_5_1"),
            D3DCOMPILE_OPTIMIZATION_LEVEL3
                | D3DCOMPILE_IEEE_STRICTNESS
                | D3DCOMPILE_WARNINGS_ARE_ERRORS,
            0,
            &mut code,
            Some(&mut said),
        )
    };
    let said = said.map(|blob| String::from_utf8_lossy(&bytes(&blob)).into_owned());
    match (result, code) {
        (Ok(()), Some(code)) => bytes(&code),
        (result, _) => panic!("{name} ({entry}): {result:?}\n{}", said.unwrap_or_default()),
    }
}

fn main() {
    let out = env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={COMMON}");
    let common = fs::read_to_string(COMMON).expect("the shared part of the shaders");
    for (path, entry, to) in SHADERS {
        println!("cargo::rerun-if-changed={path}");
        let own = fs::read_to_string(path).expect("a shader's source");
        let source = format!("#line 1 \"{COMMON}\"\n{common}\n#line 1 \"{path}\"\n{own}");
        fs::write(Path::new(&out).join(to), compile(path, &source, entry))
            .expect("a compiled shader");
    }
}
