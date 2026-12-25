//! Programs that try to do what they may not.

use std::cell::RefCell;
use std::rc::Rc;

use cellsh_runtime::{Error, Runtime};
use cellsh_shell::files::Files;
use cellsh_shell::{Answer, Io, NoAnswer, Terminal};

#[derive(Default, Clone)]
struct Recorder(Rc<RefCell<Vec<u8>>>, Files);

impl Io for Recorder {
    fn read(&mut self, _: &mut [u8]) -> usize {
        0
    }

    fn write(&mut self, _: u32, bytes: &[u8]) -> bool {
        let mut written = self.0.borrow_mut();
        written.extend(bytes);
        written.len() <= 1024 * 1024
    }

    fn files(&self) -> &Files {
        &self.1
    }

    fn random(&self) -> u32 {
        4
    }

    fn is_terminal(&self, _: u32) -> bool {
        false
    }

    fn interrupted(&self) -> bool {
        true
    }

    fn terminal(&self) -> Option<&dyn Terminal> {
        None
    }

    fn send(&self, head: &str, body: &[u8]) -> Result<Box<dyn Answer>, NoAnswer> {
        self.0.borrow_mut().extend([head.as_bytes(), body].concat());
        Ok(Box::new(Endless))
    }
}

/// An answer without an end.
struct Endless;

impl Answer for Endless {
    fn head(&self) -> &str {
        "200\na: b"
    }

    fn read(&mut self, buffer: &mut [u8]) -> Option<usize> {
        Some(buffer.len())
    }
}

fn run(program: &[u8]) -> (Result<i32, Error>, usize) {
    let recorder = Recorder::default();
    let result = Runtime::new().unwrap().run(program, &["test".into()], &[], Box::new(recorder.clone()));
    let length = recorder.0.borrow().len();
    (result, length)
}

fn run_text(text: &str) -> (Result<i32, Error>, usize) {
    run(&wat::parse_str(text).unwrap())
}

const WRITE: &str = r#"(import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
    (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
    (memory (export "memory") 1)"#;

#[test]
fn an_endless_loop_is_stopped() {
    let (result, _) = run_text(r#"(module (func (export "_start") (loop br 0)))"#);
    assert_eq!(result, Err(Error::TooManyInstructions));
}

#[test]
fn a_program_can_be_stopped() {
    let program = wat::parse_str(r#"(module (func (export "_start") (loop br 0)))"#).unwrap();
    let runtime = Runtime::new().unwrap();
    let stop = runtime.waker();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let is_done = std::sync::Arc::clone(&done);
    // Again and again, since the program may not have started the first time.
    let thread = std::thread::spawn(move || {
        while !is_done.load(std::sync::atomic::Ordering::Relaxed) {
            stop();
            std::thread::yield_now();
        }
    });
    let result = runtime.run(&program, &["test".into()], &[], Box::new(Recorder::default()));
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    thread.join().unwrap();
    assert_eq!(result, Err(Error::Interrupted));
}

#[test]
fn an_endless_loop_at_the_start_is_stopped() {
    let (result, _) = run_text(r#"(module (func $f (loop br 0)) (start $f) (func (export "_start")))"#);
    assert_eq!(result, Err(Error::TooManyInstructions));
}

#[test]
fn endless_calls_are_stopped() {
    let (result, _) = run_text(r#"(module (func $f (export "_start") call $f))"#);
    assert!(matches!(result, Err(Error::Crashed(_))));
}

#[test]
fn a_program_that_asks_for_more_does_not_start() {
    let (result, _) = run_text(
        r#"(module
            (import "wasi_snapshot_preview1" "sock_accept" (func (param i32 i32 i32) (result i32)))
            (func (export "_start")))"#,
    );
    assert_eq!(result, Err(Error::NotAllowed("wasi_snapshot_preview1.sock_accept".into())));
}

/// Opens `name` with the given numbers, and exits with what it is told.
fn open(folder: u32, name: &str, length: u32, how: u32, rights: u64) -> i32 {
    run_text(&format!(
        r#"(module
            (import "wasi_snapshot_preview1" "path_open"
              (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
            (memory (export "memory") 1)
            (data (i32.const 65500) "{name}")
            (func (export "_start") (call $exit (call $open
              (i32.const {folder}) (i32.const 0) (i32.const 65500) (i32.const {length}) (i32.const {how})
              (i64.const {rights}) (i64.const 0) (i32.const 0) (i32.const 0)))))"#
    ))
    .0
    .unwrap()
}

#[test]
fn a_program_only_finds_the_files_of_its_cell() {
    let (create, write) = (1, 1 << 6);
    assert_eq!(open(3, "/etc/passwd", 11, 0, 2), 44);
    assert_eq!(open(3, "../../etc/passwd", 16, 0, 2), 44);
    assert_eq!(open(3, "new", 3, create, write), 0);
    assert_eq!(open(3, "../../new", 9, create, write), 0);
    assert_eq!(open(3, "..", 2, 0, write), 31);
    assert_eq!(open(4, "new", 3, create, write), 8);
    assert_eq!(open(3, "new", 4000, create, write), 21);
    assert_eq!(open(3, r"\ff", 1, create, write), 28);
    assert!(!std::path::Path::new("/new").exists());
}

#[test]
fn a_program_can_only_open_so_many_files() {
    let (result, _) = run_text(
        r#"(module
            (import "wasi_snapshot_preview1" "path_open"
              (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
            (memory (export "memory") 1)
            (data (i32.const 100) "new")
            (func (export "_start") (local $error i32)
              (loop $again
                (local.set $error (call $open (i32.const 3) (i32.const 0) (i32.const 100) (i32.const 3)
                  (i32.const 1) (i64.const 64) (i64.const 0) (i32.const 0) (i32.const 0)))
                (br_if $again (i32.eqz (local.get $error))))
              (call $exit (local.get $error))))"#,
    );
    assert_eq!(result, Ok(33));
}

#[test]
fn memory_cannot_grow_past_the_limit() {
    // Exits with 1 if growing by 128 MiB succeeds.
    let (result, _) = run_text(&format!(
        r#"(module {WRITE} (func (export "_start")
            (call $exit (i32.ne (memory.grow (i32.const 2048)) (i32.const -1)))))"#
    ));
    assert_eq!(result, Ok(0));
}

#[test]
fn a_program_that_starts_too_large_does_not_run() {
    let (result, _) = run_text(r#"(module (memory 2048) (func (export "_start")))"#);
    assert!(matches!(result, Err(Error::Crashed(_))));
}

#[test]
fn a_buffer_outside_memory_is_refused() {
    let (result, length) = run_text(&format!(
        r#"(module {WRITE} (data (i32.const 0) "\f0\ff\ff\ff\ff\ff\ff\ff") (func (export "_start")
            (call $exit (call $write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8)))))"#
    ));
    assert_eq!((result, length), (Ok(21), 0));
}

#[test]
fn a_list_of_buffers_outside_memory_is_refused() {
    let (result, length) = run_text(&format!(
        r#"(module {WRITE} (func (export "_start")
            (call $exit (call $write (i32.const 1) (i32.const 65530) (i32.const -1) (i32.const 8)))))"#
    ));
    assert_eq!((result, length), (Ok(21), 0));
}

#[test]
fn only_the_standard_streams_exist() {
    let (result, _) = run_text(&format!(
        r#"(module {WRITE} (func (export "_start")
            (call $exit (call $write (i32.const 3) (i32.const 0) (i32.const 0) (i32.const 8)))))"#
    ));
    assert_eq!(result, Ok(8));
}

#[test]
fn a_program_is_told_when_its_output_is_full() {
    // Writes 64 KiB until it is refused, then exits with the reason.
    let (result, length) = run_text(&format!(
        r#"(module {WRITE} (data (i32.const 0) "\00\00\00\00\00\00\01\00") (func (export "_start")
            (local $status i32)
            (loop $again
              (local.set $status (call $write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8)))
              (br_if $again (i32.eqz (local.get $status))))
            (call $exit (local.get $status))))"#
    ));
    assert_eq!((result, length), (Ok(29), 1024 * 1024 + 65536));
}

#[test]
fn something_else_than_webassembly_is_refused() {
    assert_eq!(run(b"\x7fELF").0, Err(Error::NotAProgram));
    assert_eq!(run(b"\0asm\x01\0\0\0garbage").0, Err(Error::NotAProgram));
}

/// Runs some instructions with the functions for requests, and exits with the
/// number they leave. Also gives how much was sent.
fn http(instructions: &str) -> (Result<i32, Error>, usize) {
    run_text(&format!(
        r#"(module
            (import "cellsh" "http_send" (func $send (param i32 i32 i32 i32 i32) (result i32)))
            (import "cellsh" "http_head" (func $head (param i32 i32 i32 i32) (result i32)))
            {WRITE}
            (data (i32.const 0) "GET https://a.se/")
            (data (i32.const 32) "\ff")
            (func (export "_start") (local $i i32) (call $exit {instructions})))"#
    ))
}

#[test]
fn requests_stay_within_memory() {
    let all = "(i32.const 0) (i32.const 17)";
    assert_eq!(http(&format!("(call $send {all} (i32.const 0) (i32.const 3) (i32.const 64))")), (Ok(0), 20));
    // Nothing is sent if any of it is wrong.
    for (arguments, error) in [
        ("(i32.const 65530) (i32.const 17) (i32.const 0) (i32.const 0) (i32.const 64)", 21),
        ("(i32.const -1) (i32.const -1) (i32.const 0) (i32.const 0) (i32.const 64)", 21),
        ("(i32.const 0) (i32.const 17) (i32.const 65530) (i32.const 17) (i32.const 64)", 21),
        ("(i32.const 0) (i32.const 17) (i32.const 0) (i32.const 0) (i32.const 65533)", 21),
        ("(i32.const 0) (i32.const 40) (i32.const 0) (i32.const 0) (i32.const 64)", 3),
    ] {
        assert_eq!(http(&format!("(call $send {arguments})")), (Ok(error), 0), "{arguments}");
    }
}

#[test]
fn the_head_of_an_answer_has_room_or_is_not_written() {
    let send = "(call $send (i32.const 0) (i32.const 17) (i32.const 0) (i32.const 0) (i32.const 64))";
    let head = |arguments: &str, result: &str| {
        http(&format!("(drop {send}) (drop (call $head (i32.load (i32.const 64)) {arguments})) {result}")).0
    };
    // The length, and the first letter.
    assert_eq!(head("(i32.const 100) (i32.const 50) (i32.const 68)", "(i32.load (i32.const 68))"), Ok(8));
    assert_eq!(
        head("(i32.const 100) (i32.const 50) (i32.const 68)", "(i32.load8_u (i32.const 100))"),
        Ok(50)
    );
    assert_eq!(head("(i32.const 100) (i32.const 7) (i32.const 68)", "(i32.load (i32.const 68))"), Ok(8));
    assert_eq!(head("(i32.const 100) (i32.const 7) (i32.const 68)", "(i32.load8_u (i32.const 100))"), Ok(0));
    for arguments in [
        "(i32.const 0) (i32.const 0) (i32.const 50) (i32.const 68)",
        "(i32.const 9) (i32.const 0) (i32.const 50) (i32.const 68)",
    ] {
        assert_eq!(http(&format!("(call $head {arguments})")).0, Ok(8));
    }
}

#[test]
fn only_so_many_answers_are_open() {
    let send = "(call $send (i32.const 0) (i32.const 17) (i32.const 0) (i32.const 0) (i32.const 64))";
    let (result, sent) = http(&format!(
        "(loop $again (result i32)
            (if (i32.eqz {send}) (then (local.set $i (i32.add (local.get $i) (i32.const 1))) (br $again)))
            (local.get $i))"
    ));
    let Ok(count) = result else { panic!("{result:?}") };
    assert!(count > 50 && count <= 100, "{count}");
    assert_eq!(sent, count as usize * 17);
}
