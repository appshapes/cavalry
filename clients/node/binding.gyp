{
  "targets": [
    {
      "target_name": "cavalry_addon",
      "sources": ["src/addon.c"],
      "include_dirs": ["../../crates/cavalry-ffi/include"],
      "libraries": ["<(module_root_dir)/../../target/release/libcavalry_ffi.a"],
      "cflags": ["-std=c11", "-Wall", "-Wextra"],
      "conditions": [
        ["OS=='mac'", {
          "xcode_settings": {"OTHER_CFLAGS": ["-std=c11", "-Wall", "-Wextra"], "MACOSX_DEPLOYMENT_TARGET": "11.0"},
          "link_settings": {"libraries": ["-framework CoreFoundation", "-framework Security", "-lresolv"]}
        }],
        ["OS=='linux'", {
          "ldflags": ["-Wl,--strip-debug"],
          "link_settings": {"libraries": ["-lpthread", "-ldl", "-lm"]}
        }]
      ]
    }
  ]
}
