# Counter — reference business plugin

Declares its UI, counts in isolated storage, notifies the host.

```bash
# pack (optionally signed)
cargo run -p pluxcore-pack --manifest-path ../../crates/Cargo.toml -- \
  manifest.json counter.wat counter.ppkg

# serve
PLUXCORE_ADDR=127.0.0.1:7788 cargo run -p pluxcore-host-server \
  --manifest-path ../../crates/Cargo.toml

# hot-install, read its declared UI as an API, call it
curl -X POST --data-binary @counter.ppkg localhost:7788/plugins/install
curl localhost:7788/plugins/acme.counter/ui
curl -X POST -d 0 localhost:7788/call/acme.counter/increment
```
