fn main() {
    println!("cargo:rerun-if-changed=assets/mewser.ico");

    #[cfg(windows)]
    {
        if let Err(err) = winresource::WindowsResource::new()
            .set_icon("assets/mewser.ico")
            .compile()
        {
            panic!("failed to embed Windows icon resource: {err}");
        }
    }
}
