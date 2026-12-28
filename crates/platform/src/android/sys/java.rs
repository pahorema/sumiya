//! `com.sumiya.mangareader.Host`: one class with static functions, asked from any thread.
//!
//! Answers are numbers or bytes. Bytes hold texts, one after the other with a zero in
//! between: no name of a file, no address and no language contains one.
use jni::{
    Env, EnvUnowned, JValue, JValueOwned, JavaVM,
    errors::{Error as JniError, ThrowRuntimeExAndDefault},
    jni_sig, jni_str,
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
    if matches!(e, JniError::JniCall(jni::errors::JniError::NoMemory)) {
        return io::ErrorKind::OutOfMemory.into();
    }
    let JniError::CaughtJavaException { name, msg, .. } = &e else {
        return io::Error::other(e);
    };
    let kind = super::super::failure::kind(name, msg);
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

/// Copy the software bitmap straight into Rust memory. The decoder owns the only other pixels.
pub fn decode(bytes: &[u8], most: i64) -> io::Result<super::super::pictures::Still> {
    use super::super::pictures::Still;
    call(
        "decode",
        "Landroid/graphics/Bitmap;",
        &[Arg::Bytes(bytes), Arg::Number(most)],
        |env, answer| {
            let bitmap = answer.l()?;
            let result = (|| {
                let mut measure = |name| env.call_method(&bitmap, name, jni_sig!("()I"), &[])?.i();
                let width = measure(jni_str!("getWidth"))? as u32;
                let height = measure(jni_str!("getHeight"))? as u32;
                let stride = measure(jni_str!("getRowBytes"))? as usize;
                let size = stride * height as usize;
                let mut pixels = Vec::<u8>::new();
                if pixels.try_reserve_exact(size).is_err() {
                    return Err(JniError::JniCall(jni::errors::JniError::NoMemory));
                }
                // SAFETY: the bitmap fills exactly rowBytes * height bytes. This synchronous
                // framework method neither retains the buffer nor calls application code.
                let out = unsafe { env.new_direct_byte_buffer(pixels.as_mut_ptr(), size)? };
                env.call_method(
                    &bitmap,
                    jni_str!("copyPixelsToBuffer"),
                    jni_sig!("(Ljava/nio/Buffer;)V"),
                    &[JValue::Object(&out)],
                )?;
                // SAFETY: copyPixelsToBuffer succeeded, initializing the reserved bytes.
                unsafe { pixels.set_len(size) };
                super::super::pixels::pack(&mut pixels, width, height, stride);
                Ok(Still {
                    width,
                    height,
                    pixels,
                })
            })();
            env.call_method(&bitmap, jni_str!("recycle"), jni_sig!("()V"), &[])?;
            result
        },
    )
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

/// Called on the waiting pool thread, never the Java worker talking to the provider.
#[unsafe(no_mangle)]
extern "system" fn Java_com_sumiya_mangareader_Host_cancelled(
    _env: *mut std::ffi::c_void,
    _class: *mut std::ffi::c_void,
) -> bool {
    sumiya_core::Ctl::job_cancelled()
}

/// Like `rune::android_main!`, export the application's entry points without making it depend
/// on JNI. Preparation runs on a worker even if no Rune window is ever requested.
#[macro_export]
macro_rules! android_services {
    ($prepare:path, $enter:path, $act:path) => {
        const _: () = {
            #[unsafe(no_mangle)]
            pub extern "system" fn Java_com_sumiya_mangareader_Host_prepare(
                _: *mut ::std::ffi::c_void,
                _: *mut ::std::ffi::c_void,
            ) -> bool {
                $crate::activity::on_button($act);
                $prepare()
            }

            #[unsafe(no_mangle)]
            pub extern "system" fn Java_com_sumiya_mangareader_Host_enter(
                _: *mut ::std::ffi::c_void,
                _: *mut ::std::ffi::c_void,
            ) {
                $enter();
            }
        };
    };
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_sumiya_mangareader_Host_act<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    link: JByteArray<'local>,
) -> bool {
    env.with_env(|env| -> jni::errors::Result<bool> {
        let bytes = env.convert_byte_array(&link)?;
        Ok(std::str::from_utf8(&bytes).is_ok_and(super::super::activity::button))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_sumiya_mangareader_Host_controllerConnected(
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
    id: i32,
    on: bool,
) {
    super::super::pad::connection(id, on);
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_sumiya_mangareader_Host_controllersReleased(
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) {
    super::super::pad::release();
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_sumiya_mangareader_Host_controllerKey(
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
    id: i32,
    code: i32,
    down: bool,
) -> bool {
    super::super::pad::key(id, code, down)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_sumiya_mangareader_Host_controllerMoved(
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
    id: i32,
    x: f32,
    xf: f32,
    y: f32,
    yf: f32,
    rx: f32,
    rxf: f32,
    ry: f32,
    ryf: f32,
    l: f32,
    lf: f32,
    r: f32,
    rf: f32,
    hx: f32,
    hxf: f32,
    hy: f32,
    hyf: f32,
) -> bool {
    super::super::pad::moved(
        id,
        [
            [x, xf],
            [y, yf],
            [rx, rxf],
            [ry, ryf],
            [l, lf],
            [r, rf],
            [hx, hxf],
            [hy, hyf],
        ],
    )
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_sumiya_mangareader_Host_closeForSwitch(
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> bool {
    super::super::activity::close_for_switch()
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
