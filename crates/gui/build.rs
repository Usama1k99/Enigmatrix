//! Gives the Windows program its icon and version details.

fn main() {
    println!("cargo:rerun-if-changed=assets/Enigmatrix.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/Enigmatrix.ico").set("ProductName", "Enigmatrix").set("FileDescription", "Enigmatrix");
    if let Err(error) = resource.compile() {
        println!("cargo:warning=no program icon: {error}");
    }
}
