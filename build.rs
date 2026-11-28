// Встраивает иконку и сведения о версии в сам voice-mixer.exe (видны в Проводнике и диспетчере задач).
// Если ресурс собрать не удалось (например, нет Windows SDK), сборка не падает, а только выводит предупреждение.
fn main() {
    println!("cargo:rerun-if-changed=docs/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("docs/icon.ico");
        res.set("ProductName", "Voice Mixer");
        res.set("FileDescription", "Voice Mixer");
        if let Err(e) = res.compile() {
            println!("cargo:warning=не удалось встроить иконку в exe: {e}");
        }
    }
}
