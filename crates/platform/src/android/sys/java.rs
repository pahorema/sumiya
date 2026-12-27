//! `com.sumiya.mangareader.Host`: one class with static functions, asked from any thread.
//!
//! Answers are numbers or bytes. Bytes hold texts, one after the other with a zero in
//! between: no name of a file, no address and no language contains one.
use jni::{
    Env, EnvUnowned, JValue, JValueOwned, JavaVM,
    errors::{Error as JniError, ThrowRuntimeExAndDefault},
    objects::{JByteArray, JClass, JObject},
    refs::Global,
    signature::RuntimeMethodSignature,
    strings::JNIString,
};
use std::{
    io,
    os::fd::{FromRawFd, OwnedFd},
    sync::OnceLock,
};

struct Host {
    vm: JavaVM,
    class: Global<JClass<'static>>,
}
static HOST: OnceLock<Host> = OnceLock::new();

/// What a function of `Host` takes.
#[derive(Clone, Copy, Debug)]
pub enum Arg<'a> {
    Number(i64),
    Yes(bool),
    Text(&'a str),
    Bytes(&'a [u8]),
}
impl Arg<'_> {
    fn kind(&self) -> &'static str {
        match self {
            Self::Number(_) => "J",
            Self::Yes(_) => "Z",
            Self::Text(_) => "Ljava/lang/String;",
            Self::Bytes(_) => "[B",
        }
    }
    fn value<'local>(&self, env: &mut Env<'local>) -> jni::errors::Result<JValueOwned<'local>> {
        Ok(match self {
            Self::Number(n) => (*n).into(),
            Self::Yes(yes) => (*yes).into(),
            Self::Text(text) => env.new_string(text)?.into(),
            Self::Bytes(bytes) => env.byte_array_from_slice(bytes)?.into(),
        })
    }
}

/// The exceptions of the framework, as the errors a file would give.
fn explain(e: JniError) -> io::Error {
    let JniError::CaughtJavaException { name, msg, .. } = &e else {
        return io::Error::other(e);
    };
    let kind = match name.rsplit('.').next().unwrap_or_default() {
        "FileNotFoundException" => io::ErrorKind::NotFound,
        "SecurityException" => io::ErrorKind::PermissionDenied,
        "UnsupportedOperationException" => io::ErrorKind::Unsupported,
        // How the program that keeps the files of the device says the same.
        "IllegalArgumentException" if msg.contains("Missing file") => io::ErrorKind::NotFound,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, format!("{name}: {msg}"))
}

fn call<T>(
    name: &str,
    answer: &str,
    args: &[Arg<'_>],
    read: impl FnOnce(&mut Env<'_>, JValueOwned<'_>) -> jni::errors::Result<T>,
) -> io::Result<T> {
    let host = HOST
        .get()
        .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "not an application"))?;
    let kinds: String = args.iter().map(Arg::kind).collect();
    let made = host.vm.attach_current_thread(|env| {
        let signature = RuntimeMethodSignature::from_str(format!("({kinds}){answer}"))?;
        let mut owned = Vec::with_capacity(args.len());
        for arg in args {
            owned.push(arg.value(env)?);
        }
        let values: Vec<JValue<'_>> = owned.iter().map(JValue::from).collect();
        let answer = env.call_static_method(
            &host.class,
            JNIString::new(name),
            signature.method_signature(),
            &values,
        )?;
        read(env, answer)
    });
    made.map_err(explain)
}

/// A function that answers with a number, or with nothing worth knowing.
pub fn number(name: &str, args: &[Arg<'_>]) -> io::Result<i64> {
    call(name, "J", args, |_, answer| answer.j())
}
/// A function that answers with bytes. None at all are not an error.
pub fn bytes(name: &str, args: &[Arg<'_>]) -> io::Result<Vec<u8>> {
    call(name, "[B", args, |env, answer| {
        let array = env.cast_local::<JByteArray<'_>>(answer.l()?)?;
        if array.is_null() {
            return Ok(Vec::new());
        }
        env.convert_byte_array(&array)
    })
}
/// The same, as the texts in them.
pub fn texts(name: &str, args: &[Arg<'_>]) -> io::Result<Vec<String>> {
    bytes(name, args).map(|bytes| split(&bytes))
}
fn split(bytes: &[u8]) -> Vec<String> {
    if bytes.is_empty() {
        return Vec::new();
    }
    bytes
        .split(|b| *b == 0)
        .map(|text| String::from_utf8_lossy(text).into_owned())
        .collect()
}
/// A function that opens something and gives it away.
pub fn descriptor(name: &str, args: &[Arg<'_>]) -> io::Result<OwnedFd> {
    let fd = number(name, args)?;
    let fd = i32::try_from(fd)
        .ok()
        .filter(|fd| *fd >= 0)
        .ok_or_else(|| io::Error::other("no file was opened"))?;
    // SAFETY: `Host` detaches the descriptor from its Java object, so this is the only owner.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `Host.attach`: the first call of the application, before it has a window.
#[unsafe(no_mangle)]
extern "system" fn Java_com_sumiya_mangareader_Host_attach<'local>(
    mut env: EnvUnowned<'local>,
    class: JClass<'local>,
    context: JObject<'local>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let host = Host {
            vm: env.get_java_vm()?,
            class: env.new_global_ref(&class)?,
        };
        if HOST.set(host).is_ok() {
            rustls_platform_verifier::android::init_with_env(env, context)?;
            super::super::documents::provide();
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>();
}
/// `Host.signal`: something changed, or the activity went from one state to another.
#[unsafe(no_mangle)]
extern "system" fn Java_com_sumiya_mangareader_Host_signal<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    what: i32,
    link: JByteArray<'local>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let link = if link.is_null() {
            None
        } else {
            String::from_utf8(env.convert_byte_array(&link)?).ok()
        };
        super::super::activity::signalled(what, link);
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>();
}
/// `Host.answer`: somebody chose documents, or changed their mind. A request nobody made
/// here stands for documents another program sent.
#[unsafe(no_mangle)]
extern "system" fn Java_com_sumiya_mangareader_Host_answer<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    request: i64,
    chosen: JByteArray<'local>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let chosen = if chosen.is_null() {
            None
        } else {
            Some(split(&env.convert_byte_array(&chosen)?))
        };
        super::super::activity::answered(request, chosen);
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>();
}
