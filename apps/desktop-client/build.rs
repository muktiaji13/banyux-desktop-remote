// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

fn main() {
    println!("cargo:rerun-if-changed=csrc/vte_shim.c");

    if std::env::var_os("CARGO_FEATURE_GTK_UI").is_some() {
        let mut build = cc::Build::new();
        build.file("csrc/vte_shim.c").opt_level(2).warnings(false);

        for pkg in ["gtk4", "vte-2.91-gtk4"] {
            let lib = pkg_config::Config::new().probe(pkg).unwrap_or_else(|e| {
                panic!("Required GTK4/VTE4 library '{pkg}' missing via pkg-config: {e}")
            });
            for inc in &lib.include_paths {
                build.include(inc);
            }
        }

        build.compile("bdr_vte_shim");
    }
}
