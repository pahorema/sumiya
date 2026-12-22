//! The inside of a worker process: one JVM, and the two pipes its Java side reads and
//! writes through.
#![allow(unsafe_code)]

use crate::{
    os,
    protocol::{self, Setup},
};
use jni::{
    Env, InitArgsBuilder, JavaVM, NativeMethod,
    errors::Error as JniError,
    jni_sig, jni_str, native_method,
    objects::{JByteArray, JClass},
    sys::jint,
};
use std::{
    fs::File,
    sync::{Mutex, OnceLock, PoisonError},
};
use sumiya_core::{Context, Error, ErrorKind, Result, ensure};

struct Pipes {
    input: Mutex<File>,
    output: Mutex<File>,
}
static PIPES: OnceLock<Pipes> = OnceLock::new();

const NATIVE: [NativeMethod; 2] = [
    native_method! { static fn receive() -> [jbyte] },
    native_method! { static fn send(head: [jbyte], body: [jbyte], length: jint) },
];

fn broken(e: &std::io::Error) -> JniError {
    JniError::ParseFailed(format!("pipe: {e}"))
}

fn receive<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
) -> std::result::Result<JByteArray<'local>, JniError> {
    let Some(pipes) = PIPES.get() else {
        return Ok(JByteArray::null());
    };
    let mut input = pipes.input.lock().unwrap_or_else(PoisonError::into_inner);
    match protocol::read_frame(&mut *input, protocol::REQUEST_LIMIT, 0) {
        Ok(Some((head, _))) => env.byte_array_from_slice(&head),
        Ok(None) => Ok(JByteArray::null()),
        Err(e) => Err(broken(&e)),
    }
}

fn send<'local>(
    env: &mut Env<'local>,
    _class: JClass<'local>,
    head: JByteArray<'local>,
    body: JByteArray<'local>,
    length: jint,
) -> std::result::Result<(), JniError> {
    let Some(pipes) = PIPES.get() else {
        return Ok(());
    };
    let head = env.convert_byte_array(&head)?;
    let mut raw = vec![0i8; usize::try_from(length).unwrap_or_default()];
    body.get_region(env, 0, &mut raw)?;
    let body: Vec<u8> = raw.into_iter().map(i8::cast_unsigned).collect();
    let mut output = pipes.output.lock().unwrap_or_else(PoisonError::into_inner);
    protocol::write_frame(&mut *output, &head, &body).map_err(|e| broken(&e))
}

/// Everything a worker process does. `main` calls this and nothing else when the first
/// argument is `--jvm`. The pool adds the numbers of the two pipes as last arguments.
pub fn worker_main() -> Result<()> {
    let mut numbers = std::env::args().rev().take(2).map(|n| {
        n.parse::<usize>()
            .or_kind(ErrorKind::Invalid, "pipe number")
    });
    let mut next = || {
        numbers
            .next()
            .unwrap_or_else(|| Err(Error::new(ErrorKind::Invalid, "started by hand")))
    };
    let (output, input) = (next()?, next()?);
    let (mut input, output) = (os::adopt(input)?, os::adopt(output)?);
    let (setup, _) = protocol::read_frame(&mut input, protocol::REQUEST_LIMIT, 0)?
        .or_kind(ErrorKind::Worker, "no instructions")?;
    let setup: Setup = serde_json::from_slice(&setup)?;
    let pipes = PIPES.get_or_init(|| Pipes {
        input: Mutex::new(input),
        output: Mutex::new(output),
    });
    let served = os::raise(&setup.fence).and_then(|()| serve(&setup));
    served.inspect_err(|e| {
        let line = serde_json::json!({"id": 0, "log": e.report()}).to_string();
        let mut output = pipes.output.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = protocol::write_frame(&mut *output, line.as_bytes(), &[]);
    })?;
    // Threads of the extension may still run: do not wait for them.
    std::process::exit(0)
}

fn serve(setup: &Setup) -> Result<()> {
    ensure!(
        setup.jvm_dll.is_absolute(),
        Invalid,
        "the JVM needs a full path"
    );
    let mut args = InitArgsBuilder::new();
    for option in &setup.options {
        args = args.option(option);
    }
    let args = args.build().or_kind(ErrorKind::Worker, "JVM options")?;
    let vm = JavaVM::with_libjvm(args, || Ok(&setup.jvm_dll))
        .or_kind(ErrorKind::Worker, "starting the JVM")?;
    let home = setup.home.to_string_lossy();
    vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let host = env.find_class(jni_str!("sumiya/Host"))?;
        // SAFETY: both functions are static methods of `Host` declared with exactly
        // these signatures, and both functions above take the class as second argument.
        unsafe { env.register_native_methods(&host, &NATIVE)? };
        let home = env.new_string(&home)?;
        env.call_static_method(
            &host,
            jni_str!("serve"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[(&home).into()],
        )?;
        Ok(())
    })
    .or_kind(ErrorKind::Worker, "the extension host stopped")
}
