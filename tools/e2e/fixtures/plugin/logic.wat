;; The end-to-end test's fixture plugin: logs "started" when loaded, logs every delivery
;; it receives as it arrived (JSON), and acknowledges each batch of events with an `ack`
;; request whose call id is the batch number. `logic.wasm` is this file compiled
;; (`cargo test -p plugins --test fixture_plugin` checks that they match and rewrites
;; the binary with UPDATE_FIXTURES=1).
(module
  (import "nl" "nl_send" (func $send (param i32 i32 i32 i32) (result i32)))
  (import "nl" "nl_log" (func $log (param i32 i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "started")
  (data (i32.const 16) "\"batch\":")
  (data (i32.const 32) "{\"call\":")
  (data (i32.const 48) ",\"request\":{\"req\":\"ack\",\"batch\":")
  (data (i32.const 96) "}}")
  ;; Inputs from the host are allocated from 4096 up and freed after each call; the
  ;; request is built at 2048.
  (global $bump (mut i32) (i32.const 4096))

  (func (export "nl_alloc") (param $len i32) (result i32)
    (local $p i32)
    (local $need i32)
    (local $have i32)
    (local.set $p (global.get $bump))
    (local.set $need (i32.add (local.get $p) (local.get $len)))
    (local.set $have (i32.mul (memory.size) (i32.const 65536)))
    (if (i32.gt_u (local.get $need) (local.get $have))
      (then
        (if (i32.lt_s
              (memory.grow
                (i32.add
                  (i32.div_u (i32.sub (local.get $need) (local.get $have)) (i32.const 65536))
                  (i32.const 1)))
              (i32.const 0))
          (then (return (i32.const 0))))))
    (global.set $bump (local.get $need))
    (local.get $p))

  (func (export "nl_start") (param $ptr i32) (param $len i32) (result i32)
    (call $log (i32.const 1) (i32.const 0) (i32.const 7))
    (global.set $bump (i32.const 4096))
    (i32.const 0))

  ;; Copies $len bytes from $from to $to; returns the end of the copy.
  (func $copy (param $to i32) (param $from i32) (param $len i32) (result i32)
    (local $i i32)
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (i32.store8
          (i32.add (local.get $to) (local.get $i))
          (i32.load8_u (i32.add (local.get $from) (local.get $i))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next)))
    (i32.add (local.get $to) (local.get $len)))

  ;; The offset just after the first `"batch":` in the message, or -1.
  (func $find (param $ptr i32) (param $len i32) (result i32)
    (local $i i32)
    (local $j i32)
    (block $absent
      (loop $outer
        (br_if $absent (i32.gt_s (i32.add (local.get $i) (i32.const 8)) (local.get $len)))
        (local.set $j (i32.const 0))
        (block $mismatch
          (loop $inner
            (br_if $mismatch
              (i32.ne
                (i32.load8_u (i32.add (local.get $ptr) (i32.add (local.get $i) (local.get $j))))
                (i32.load8_u (i32.add (i32.const 16) (local.get $j)))))
            (local.set $j (i32.add (local.get $j) (i32.const 1)))
            (br_if $inner (i32.lt_u (local.get $j) (i32.const 8)))
            (return (i32.add (local.get $i) (i32.const 8)))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $outer)))
    (i32.const -1))

  (func (export "nl_handle")
    (param $ptr i32) (param $len i32) (param $data i32) (param $data_len i32)
    (result i32)
    (local $at i32)
    (local $end i32)
    (local $out i32)
    (call $log (i32.const 1) (local.get $ptr) (local.get $len))
    (local.set $at (call $find (local.get $ptr) (local.get $len)))
    (if (i32.ge_s (local.get $at) (i32.const 0))
      (then
        (local.set $end (local.get $at))
        (block $stop
          (loop $digit
            (br_if $stop (i32.ge_u (local.get $end) (local.get $len)))
            (br_if $stop
              (i32.gt_u
                (i32.sub (i32.load8_u (i32.add (local.get $ptr) (local.get $end))) (i32.const 48))
                (i32.const 9)))
            (local.set $end (i32.add (local.get $end) (i32.const 1)))
            (br $digit)))
        (local.set $out (call $copy (i32.const 2048) (i32.const 32) (i32.const 8)))
        (local.set $out
          (call $copy (local.get $out)
            (i32.add (local.get $ptr) (local.get $at))
            (i32.sub (local.get $end) (local.get $at))))
        (local.set $out (call $copy (local.get $out) (i32.const 48) (i32.const 32)))
        (local.set $out
          (call $copy (local.get $out)
            (i32.add (local.get $ptr) (local.get $at))
            (i32.sub (local.get $end) (local.get $at))))
        (local.set $out (call $copy (local.get $out) (i32.const 96) (i32.const 2)))
        (drop
          (call $send
            (i32.const 2048)
            (i32.sub (local.get $out) (i32.const 2048))
            (i32.const 0)
            (i32.const 0)))))
    (global.set $bump (i32.const 4096))
    (i32.const 0)))
