//! Turns `ui/app.slint` into Rust, and puts the icon, the version and the manifest into oc24.exe.
//! The `.res` file is written by hand, as in the engine's build.rs, so no resource compiler is
//! needed.

use std::path::PathBuf;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u16 = 0x0409;
const ICON: &str = "../assets/oc24.ico";
/// Today's look for Windows' own controls, sharp text on every screen, and long paths.
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
  </windowsSettings></application>
</assembly>"#;

fn main() {
    let config = slint_build::CompilerConfiguration::new().with_edition((1, 19)).with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("ui/app.slint");

    println!("cargo:rerun-if-changed={ICON}");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let mut res = Vec::new();
    entry(&mut res, 0, 0, 0, &[]);
    icon(&mut res, &std::fs::read(ICON).expect(ICON));
    entry(&mut res, RT_VERSION, 1, 0x30, &version(env!("CARGO_PKG_VERSION")));
    entry(&mut res, RT_MANIFEST, 1, 0x30, MANIFEST.as_bytes());
    let path = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("oc24.res");
    std::fs::write(&path, res).expect("writing oc24.res");
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn pad(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// One entry of a `.res` file, with ordinal type and name.
fn entry(out: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(kind.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(name.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(flags.to_le_bytes());
    out.extend(LANG_EN_US.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(data);
    pad(out);
}

/// The pictures of an `.ico` file, and icon 1 that names them.
fn icon(res: &mut Vec<u8>, ico: &[u8]) {
    let count = u16_at(ico, 4) as usize;
    let mut group = Vec::new();
    group.extend(0u16.to_le_bytes());
    group.extend(1u16.to_le_bytes());
    group.extend((count as u16).to_le_bytes());
    for i in 0..count {
        let at = 6 + 16 * i;
        let size = u32_at(ico, at + 8) as usize;
        let offset = u32_at(ico, at + 12) as usize;
        let id = (i + 1) as u16;
        entry(res, RT_ICON, id, 0x1010, &ico[offset..offset + size]);
        group.extend(&ico[at..at + 8]);
        group.extend((size as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    entry(res, RT_GROUP_ICON, 1, 0x1030, &group);
}

/// One block of a version resource: its name, its value (text or bytes) and the blocks inside it.
fn block(name: &str, text: bool, value: &[u8], inside: &[Vec<u8>]) -> Vec<u8> {
    let units = if text { value.len() / 2 } else { value.len() };
    let mut out = Vec::new();
    out.extend([0, 0]);
    out.extend((units as u16).to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(utf16(name));
    pad(&mut out);
    out.extend(value);
    for child in inside {
        pad(&mut out);
        out.extend(child);
    }
    let length = out.len() as u16;
    out[..2].copy_from_slice(&length.to_le_bytes());
    out
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// What Windows shows in the Details of oc24.exe.
fn version(number: &str) -> Vec<u8> {
    let parts: Vec<u32> = number.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    let part = |i: usize| parts.get(i).copied().unwrap_or(0);
    let (high, low) = (part(0) << 16 | part(1), part(2) << 16);
    // VS_FIXEDFILEINFO: signature, its version, file and product versions, flags, Windows program.
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x0001_0000, high, low, high, low, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let words = [
        ("FileDescription", "One Click 24"),
        ("FileVersion", number),
        ("LegalCopyright", "GPL-3.0"),
        ("OriginalFilename", "oc24.exe"),
        ("ProductName", "One Click 24"),
        ("ProductVersion", number),
    ];
    let strings: Vec<Vec<u8>> = words.iter().map(|(name, value)| block(name, true, &utf16(value), &[])).collect();
    let table = block("040904b0", true, &[], &strings);
    let language = block("Translation", false, &[0x09, 0x04, 0xB0, 0x04], &[]);
    block("VS_VERSION_INFO", false, &fixed, &[block("StringFileInfo", true, &[], &[table]), block("VarFileInfo", true, &[], &[language])])
}
