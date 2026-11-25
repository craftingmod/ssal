use std::{fs, path::Path};

fn add_dir(
    mut builder: rsbinder_aidl::Builder,
    dir: &Path,
    version: i32,
    hash: &str,
) -> rsbinder_aidl::Builder {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("aidl"))
        .collect();
    files.sort();
    for file in files {
        builder = builder.source(file).version(version).hash(hash);
    }
    builder
}

fn main() {
    println!("cargo:rerun-if-changed=camera-aidl");
    let root = Path::new("camera-aidl");
    let mut builder = rsbinder_aidl::Builder::new().include_dir(root);
    builder = add_dir(
        builder,
        &root.join("android/hardware/common"),
        2,
        "c32ddfdeb69c6e4a8a45519e6f9a39c4b66fd99f",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/common/fmq"),
        1,
        "12cf0ce8614557cc0efe73bdf011f5193f7a8653",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/graphics/common"),
        4,
        "2ffe53b41f7934f44da0187df9bf6e4b85e0a835",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/camera/metadata"),
        1,
        "2889598d730a45e806848262734525a1983f3e60",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/camera/common"),
        1,
        "ef5889d8da1473ff5d2855c92b4942e0c050d0c7",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/camera/device"),
        1,
        "ef5889d8da1473ff5d2855c92b4942e0c050d0c7",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/camera/provider"),
        1,
        "ef5889d8da1473ff5d2855c92b4942e0c050d0c7",
    );
    builder
        .output("camera")
        .generate()
        .expect("generate Camera AIDL");
}
