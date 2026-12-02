;; The end-to-end test's request fixture plugin: logs "started" when loaded and every
;; delivery it receives as it arrived (JSON), acknowledges each batch of events with an
;; `ack` request whose call id is the batch number, and sends fixed requests:
;; - when loaded: `timer_set` for a timer "tick" every 60 s;
;; - after every delivery other than a reply: `storage_get` of "seen", `config_get`,
;;   `notify`, then `storage_set` of "seen" to true, with call ids from 1000000 up.
;; The browser's replies are deliveries too, so they are logged. `logic.wasm` is this
;; file compiled (`cargo test -p plugins --test fixture_plugin` checks that they match
;; and rewrites the binary with UPDATE_FIXTURES=1).
(module
  (import "nl" "nl_send" (func $send (param i32 i32 i32 i32) (result i32)))
  (import "nl" "nl_log" (func $log (param i32 i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "started")
  (data (i32.const 16) "\"batch\":")
  (data (i32.const 32) "\"d\":\"reply\"")
  (data (i32.const 48) "{\"call\":")
  (data (i32.const 64) ",\"request\":{\"req\":\"ack\",\"batch\":")
  (data (i32.const 96) ",\"request\":")
  (data (i32.const 112) "}")
  (data (i32.const 128) "{\"req\":\"timer_set\",\"timer\":\"tick\",\"after_ms\":60000,\"every_ms\":60000}")
  (data (i32.const 208) "{\"req\":\"storage_get\",\"key\":\"seen\"}")
  (data (i32.const 256) "{\"req\":\"config_get\"}")
  (data (i32.const 288) "{\"req\":\"notify\",\"text\":\"Hello from the request fixture\"}")
  (data (i32.const 352) "{\"req\":\"storage_set\",\"key\":\"seen\",\"value\":true}")
  ;; Inputs from the host are allocated from 4096 up and freed after each call; a
  ;; request is built at 2048.
  (global $bump (mut i32) (i32.const 4096))
  ;; The next call id of the fixed requests; batches use their own number.
  (global $call (mut i32) (i32.const 1000000))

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

  ;; Writes $n in decimal at $to; returns the end.
  (func $decimal (param $to i32) (param $n i32) (result i32)
    (local $digits i32)
    (local $rest i32)
    (local $end i32)
    (local.set $rest (local.get $n))
    (local.set $digits (i32.const 1))
    (block $counted
      (loop $count
        (br_if $counted (i32.lt_u (local.get $rest) (i32.const 10)))
        (local.set $rest (i32.div_u (local.get $rest) (i32.const 10)))
        (local.set $digits (i32.add (local.get $digits) (i32.const 1)))
        (br $count)))
    (local.set $end (i32.add (local.get $to) (local.get $digits)))
    (local.set $rest (local.get $n))
    (loop $write
      (local.set $digits (i32.sub (local.get $digits) (i32.const 1)))
      (i32.store8
        (i32.add (local.get $to) (local.get $digits))
        (i32.add (i32.const 48) (i32.rem_u (local.get $rest) (i32.const 10))))
      (local.set $rest (i32.div_u (local.get $rest) (i32.const 10)))
      (br_if $write (i32.gt_u (local.get $digits) (i32.const 0))))
    (local.get $end))

  ;; Sends `{"call":<next id>,"request":<the $len bytes at $req>}`.
  (func $request (param $req i32) (param $len i32)
    (local $out i32)
    (local.set $out (call $copy (i32.const 2048) (i32.const 48) (i32.const 8)))
    (local.set $out (call $decimal (local.get $out) (global.get $call)))
    (global.set $call (i32.add (global.get $call) (i32.const 1)))
    (local.set $out (call $copy (local.get $out) (i32.const 96) (i32.const 11)))
    (local.set $out (call $copy (local.get $out) (local.get $req) (local.get $len)))
    (local.set $out (call $copy (local.get $out) (i32.const 112) (i32.const 1)))
    (drop
      (call $send
        (i32.const 2048)
        (i32.sub (local.get $out) (i32.const 2048))
        (i32.const 0)
        (i32.const 0))))

  (func (export "nl_start") (param $ptr i32) (param $len i32) (result i32)
    (call $log (i32.const 1) (i32.const 0) (i32.const 7))
    (call $request (i32.const 128) (i32.const 68))
    (global.set $bump (i32.const 4096))
    (i32.const 0))

  ;; The offset just after the first occurrence of the $plen bytes at $pat in the
  ;; message, or -1.
  (func $find (param $ptr i32) (param $len i32) (param $pat i32) (param $plen i32) (result i32)
    (local $i i32)
    (local $j i32)
    (block $absent
      (loop $outer
        (br_if $absent (i32.gt_s (i32.add (local.get $i) (local.get $plen)) (local.get $len)))
        (local.set $j (i32.const 0))
        (block $mismatch
          (loop $inner
            (br_if $mismatch
              (i32.ne
                (i32.load8_u (i32.add (local.get $ptr) (i32.add (local.get $i) (local.get $j))))
                (i32.load8_u (i32.add (local.get $pat) (local.get $j)))))
            (local.set $j (i32.add (local.get $j) (i32.const 1)))
            (br_if $inner (i32.lt_u (local.get $j) (local.get $plen)))
            (return (i32.add (local.get $i) (local.get $plen)))))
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
    (if (i32.ge_s
          (call $find (local.get $ptr) (local.get $len) (i32.const 32) (i32.const 11))
          (i32.const 0))
      (then
        (global.set $bump (i32.const 4096))
        (return (i32.const 0))))
    (local.set $at
      (call $find (local.get $ptr) (local.get $len) (i32.const 16) (i32.const 8)))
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
        (local.set $out (call $copy (i32.const 2048) (i32.const 48) (i32.const 8)))
        (local.set $out
          (call $copy (local.get $out)
            (i32.add (local.get $ptr) (local.get $at))
            (i32.sub (local.get $end) (local.get $at))))
        (local.set $out (call $copy (local.get $out) (i32.const 64) (i32.const 32)))
        (local.set $out
          (call $copy (local.get $out)
            (i32.add (local.get $ptr) (local.get $at))
            (i32.sub (local.get $end) (local.get $at))))
        (local.set $out (call $copy (local.get $out) (i32.const 112) (i32.const 1)))
        (local.set $out (call $copy (local.get $out) (i32.const 112) (i32.const 1)))
        (drop
          (call $send
            (i32.const 2048)
            (i32.sub (local.get $out) (i32.const 2048))
            (i32.const 0)
            (i32.const 0)))))
    (call $request (i32.const 208) (i32.const 34))
    (call $request (i32.const 256) (i32.const 20))
    (call $request (i32.const 288) (i32.const 56))
    (call $request (i32.const 352) (i32.const 47))
    (global.set $bump (i32.const 4096))
    (i32.const 0)))
