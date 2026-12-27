;; Counter: the reference business plugin.
;; - declares its UI (ui_ptr/ui_len -> UiNode JSON in memory)
;; - counts invocations in isolated storage
;; - notifies the host on every increment
(module
  (import "pluxcore" "storage_get" (func $get (param i64) (result i64)))
  (import "pluxcore" "storage_set" (func $set (param i64 i64)))
  (import "pluxcore" "notify" (func $notify (param i64)))
  (memory (export "memory") 1)
  (data (i32.const 0) "{\"kind\":\"column\",\"children\":[{\"kind\":\"text\",\"content\":\"Counter\"},{\"kind\":\"button\",\"label\":\"+1\",\"action\":\"increment\"}]}")
  (func (export "ui_ptr") (result i32) (i32.const 0))
  (func (export "ui_len") (result i32) (i32.const 118))
  (func (export "increment") (param i64) (result i64)
    (local $next i64)
    (local.set $next (i64.add (call $get (i64.const 1)) (i64.const 1)))
    (call $set (i64.const 1) (local.get $next))
    (call $notify (local.get $next))
    (local.get $next))
  (func (export "value") (param i64) (result i64)
    (call $get (i64.const 1))))
