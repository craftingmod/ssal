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
        "6a780550f6e6965d6969fd7964c3ca81b6b0ccdf",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/graphics/common"),
        6,
        "77f2fb445fe7fefedad217ef45a1151c8e7fdaa8",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/camera/metadata"),
        1,
        "070719d32c4dd88360ee5ccc25f70280374a0a89",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/camera/common"),
        1,
        "d1a423213d80e15de2b10e54d908ac5c29644fef",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/camera/device"),
        1,
        "ef5889d8da1473ff5dfc481b9ce32a3f173ea048",
    );
    builder = add_dir(
        builder,
        &root.join("android/hardware/camera/provider"),
        1,
        "5904a53ea55472ca9b45b731cb148c65d1090ba5",
    );
    builder
        .output("camera")
        .generate()
        .expect("generate Camera AIDL");
}
