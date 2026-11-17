// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Embeds the icon, version info and an application manifest in FnSpeak.exe.
//! Only when building for Windows; elsewhere the crate is a stub.

fn main() {
    println!("cargo:rerun-if-changed=assets/FnSpeak.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    // Resource id 1, which the tray loads for its icon.
    res.set_icon_with_id("assets/FnSpeak.ico", "1");
    res.set("FileDescription", "FnSpeak");
    res.set("ProductName", "FnSpeak");
    res.set("LegalCopyright", "© 2026 Ryan Dewsnap. AGPL-3.0-or-later.");
    // Per-monitor DPI awareness so the pill and window are sharp on every
    // screen, and the modern common controls for the dialogs.
    res.set_manifest(
        r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>"#,
    );
    if let Err(e) = res.compile() {
        // A build without the Windows SDK's rc.exe still works, just without an icon.
        println!("cargo:warning=couldn't embed the icon and manifest: {e}");
    }
}
