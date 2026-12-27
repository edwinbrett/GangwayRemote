fn main() {
    // Tauri doesn't watch it, and would leave the old icon in the exe.
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build()
}
