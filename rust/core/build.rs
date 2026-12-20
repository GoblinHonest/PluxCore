fn main() {
    uniffi::generate_scaffolding("src/pluxcore.udl").unwrap_or_default();
}
