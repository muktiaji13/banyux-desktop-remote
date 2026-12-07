// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

fn main() {
    println!("cargo:rerun-if-changed=csrc/codec_shim.c");
    println!("cargo:rerun-if-changed=csrc/x11_capture_shim.c");
    println!("cargo:rerun-if-changed=csrc/x11_input_shim.c");

    let mut build = cc::Build::new();
    build
        .file("csrc/codec_shim.c")
        .file("csrc/x11_capture_shim.c")
        .file("csrc/x11_input_shim.c")
        .opt_level(2)
        .warnings(false);

    for pkg in [
        "openh264",
        "libturbojpeg",
        "libzstd",
        "x11",
        "xext",
        "xdamage",
        "xfixes",
        "xrandr",
        "xtst",
    ] {
        let lib = pkg_config::Config::new().probe(pkg).unwrap_or_else(|e| {
            panic!("Required system library '{pkg}' missing via pkg-config: {e}")
        });
        for inc in &lib.include_paths {
            build.include(inc);
        }
    }

    build.compile("bdr_backends_shim");
}
