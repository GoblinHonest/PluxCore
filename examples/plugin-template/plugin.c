/* PluxCore plugin in C: same ABI as the Rust template.
 * Build: clang --target=wasm32 -nostdlib -Wl,--no-entry \
 *          -Wl,--export=run -o plugin.wasm plugin.c
 * Declare clock/storage/notify in manifest.json. */
__attribute__((import_module("pluxcore"), import_name("clock")))
long long clock_ms(void);
__attribute__((import_module("pluxcore"), import_name("storage_get")))
long long storage_get(long long key);
__attribute__((import_module("pluxcore"), import_name("storage_set")))
void storage_set(long long key, long long value);
__attribute__((import_module("pluxcore"), import_name("notify")))
void notify(long long code);

long long run(long long arg) {
    (void)arg;
    long long count = storage_get(1) + 1;
    storage_set(1, count);
    notify(count);
    (void)clock_ms();
    return count;
}
