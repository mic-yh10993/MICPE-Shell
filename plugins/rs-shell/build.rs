fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    embed_resource::compile("app.rc", embed_resource::NONE).manifest_required().unwrap(); // icon + Common Controls v6 manifest
    // Keep the load-time import table to the core DLLs (kernel32/user32/gdi32/advapi32 + the Rust
    // runtime's ntdll/bcryptprimitives/api-ms-win-core-synch): everything else is delay-loaded, so a
    // slim PE missing one of these DLLs still starts the shell and only loses the feature behind it.
    // dwmapi/gdiplus/wlanapi/BluetoothAPIs are already loaded at runtime by winrust-common::dynapi.
    println!("cargo:rustc-link-lib=delayimp");
    for dll in [
        "ole32.dll",
        "shell32.dll",
        "combase.dll",
        "oleaut32.dll",
        "propsys.dll",
        "comctl32.dll",
        "comdlg32.dll",
        "uxtheme.dll",
        "iphlpapi.dll",
        "powrprof.dll",
        "msimg32.dll",
        "ws2_32.dll",
        "version.dll",
        "pdh.dll",
        "psapi.dll",
        "rasapi32.dll",
        "wininet.dll",
        "wevtapi.dll",
        "wintrust.dll",
        "dxgi.dll",
        "setupapi.dll",
    ] {
        println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}");
    }
}
