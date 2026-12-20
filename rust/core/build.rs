fn main() {
    uniffi::generate_scaffolding("src/miucore.udl").unwrap_or_default();
}
