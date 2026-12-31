fn main() {
    #[cfg(windows)]
    {
        let mut r = winresource::WindowsResource::new();
        r.set("ProductName", "Clipdat")
            .set("FileDescription", "Clipdat")
            .set("CompanyName", "Static Forge")
            .set("LegalCopyright", "© 2026 Static Forge. GPL-3.0-or-later")
            .set("OriginalFilename", "clipdat.exe");
        r.compile().expect("datos de versión del exe");
    }
}
