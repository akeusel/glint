//! Windows resources shared by every Glint executable, generated at build time:
//!
//! * the application icon (resource id 1, also used by dialogs);
//! * `VERSIONINFO`, from the crate version (Explorer > Properties > Details);
//! * an application manifest: Windows 10/11, per-monitor DPI awareness (crisp
//!   menus and icons), UTF-8 code page, Common Controls 6 (modern dialogs), and
//!   `asInvoker`: privileges are requested explicitly, never by manifest.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

pub struct Resources<'a> {
    /// `FileDescription`, shown by Task Manager and the UAC prompt.
    pub description: &'a str,
    /// File name of the executable, e.g. `glint.exe`.
    pub file_name: &'a str,
}

impl Resources<'_> {
    /// Writes the resource script and links it into the executable being built.
    /// No-op outside Windows/MSVC targets.
    pub fn embed(&self) {
        if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
            return;
        }
        let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let icon = root.join("assets/glint.ico").canonicalize().expect("assets/glint.ico exists");
        println!("cargo:rerun-if-changed={}", icon.display());

        let version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION is set by Cargo");
        let mut parts = version.split(['.', '-']).map(|p| p.parse::<u16>().unwrap_or(0));
        let v = [0; 4].map(|_: u16| parts.next().unwrap_or(0));
        let dotted = format!("{}.{}.{}.{}", v[0], v[1], v[2], v[3]);

        let manifest = out.join("app.manifest");
        fs::write(&manifest, self.manifest(&dotted)).expect("write manifest");

        let mut rc = String::new();
        let path = |p: &Path| p.display().to_string().replace('\\', "/");
        let _ = writeln!(rc, "#pragma code_page(65001)");
        let _ = writeln!(rc, "1 ICON \"{}\"", path(&icon));
        let _ = writeln!(rc, "1 24 \"{}\"", path(&manifest)); // RT_MANIFEST, CREATEPROCESS_MANIFEST_RESOURCE_ID
        let _ = writeln!(
            rc,
            r#"1 VERSIONINFO
FILEVERSION {c}
PRODUCTVERSION {c}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Glint"
      VALUE "ProductName", "Glint"
      VALUE "FileDescription", "{desc}"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "{file}"
      VALUE "InternalName", "{file}"
      VALUE "LegalCopyright", "© Glint. GPL-3.0-or-later."
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END"#,
            c = v.map(|n| n.to_string()).join(","),
            desc = self.description,
            file = self.file_name,
        );
        let script = out.join("glint.rc");
        fs::write(&script, rc).expect("write resource script");
        embed_resource::compile(&script, embed_resource::NONE).manifest_required().expect("compile Windows resources");
    }

    fn manifest(&self, version: &str) -> String {
        let name = self.file_name.trim_end_matches(".exe");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="Glint.{name}" version="{version}" processorArchitecture="*"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges>
      <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
    </requestedPrivileges></security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application><supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/></application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
      processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
</assembly>
"#
        )
    }
}
