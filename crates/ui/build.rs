//! Adds the manifest (DPI, Windows 10/11) and the icon to the exe.
//! The `.res` file is written by hand so that no resource compiler is needed on Linux.

#[path = "src/icon.rs"]
mod icon;

use std::{env, fs, path::Path};

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#;

// "asInvoker", because the tray icon runs for every user. The full window asks for administrator
// rights itself, see `src/win/mod.rs`.

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    let res = Path::new(&env::var("OUT_DIR").unwrap()).join("rewind-ui.res");
    fs::write(&res, resources()).unwrap();
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins={}", res.display());
        println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
    }
}

fn resources() -> Vec<u8> {
    let mut res = Vec::new();
    resource(&mut res, 0, 0, &[]);
    resource(&mut res, RT_MANIFEST, 1, MANIFEST.as_bytes());

    let sizes = [16u32, 24, 32, 48, 64];
    let mut group = Vec::new();
    group.extend(
        [0u16, 1, sizes.len() as u16]
            .iter()
            .flat_map(|v| v.to_le_bytes()),
    );
    for (index, &size) in sizes.iter().enumerate() {
        let id = index as u16 + 1;
        let image = icon::bitmap(icon::Kind::Program, size);
        resource(&mut res, RT_ICON, id, &image);
        group.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((image.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    resource(&mut res, RT_GROUP_ICON, 1, &group);
    res
}

fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for v in [0xFFFF, kind, 0xFFFF, id] {
        out.extend(v.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(0x409u16.to_le_bytes());
    out.extend([0; 8]);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}
