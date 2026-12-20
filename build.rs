use std::path::PathBuf;

fn main() {
    let asio = PathBuf::from("third_party/asiosdk");
    if !asio.join("common/asio.cpp").exists() {
        panic!(
            "Steinberg ASIO SDK not found at '{}'. Download the ASIO SDK from https://www.steinberg.net/developers/ and unpack it into third_party/asiosdk/.",
            asio.display()
        );
    }

    // Compile Steinberg ASIO host WITHOUT UNICODE/_UNICODE because asiolist.cpp
    // calls narrow Win32 registry APIs (RegOpenKey / CharLowerBuff).
    let mut a = cc::Build::new();
    a.cpp(true)
        .std("c++17")
        .flag_if_supported("/EHsc")
        .include("cpp")
        .include(asio.join("common"))
        .include(asio.join("host"))
        .include(asio.join("host/pc"))
        .define("RELEASE", None)
        .file("cpp/asio_engine.cpp")
        .file(asio.join("common/asio.cpp"))
        .file(asio.join("host/asiodrivers.cpp"))
        .file(asio.join("host/pc/asiolist.cpp"));
    a.compile("asioshim");

    for lib in ["ole32", "oleaut32", "user32", "advapi32", "avrt"] {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
    println!("cargo:rerun-if-changed=cpp/asio_engine.h");
    println!("cargo:rerun-if-changed=cpp/asio_engine.cpp");
}
