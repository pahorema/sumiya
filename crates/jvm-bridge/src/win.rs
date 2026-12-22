//! The Win32 calls that start, confine and watch a worker process. All the unsafe code
//! of the host side is in this file.
#![allow(unsafe_code)]

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString, c_void},
    fs::File,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
    time::Duration,
};
use sumiya_core::{Context, Error, ErrorKind, Result, ensure};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, HANDLE, HANDLE_FLAG_INHERIT, HLOCAL, LocalFree,
            SetHandleInformation, WAIT_OBJECT_0, WIN32_ERROR,
        },
        Security::{
            ACL,
            Authorization::*,
            CONTAINER_INHERIT_ACE, CreateRestrictedToken, DACL_SECURITY_INFORMATION,
            DISABLE_MAX_PRIVILEGE, DeriveCapabilitySidsFromName, FreeSid,
            GetSecurityDescriptorSacl,
            Isolation::{
                CreateAppContainerProfile, DeleteAppContainerProfile,
                DeriveAppContainerSidFromAppContainerName,
            },
            LABEL_SECURITY_INFORMATION, NO_INHERITANCE, OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR,
            PSID, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ALL_ACCESS,
            TOKEN_MANDATORY_LABEL, TokenIntegrityLevel,
        },
        Storage::FileSystem::{
            DELETE, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        },
        System::{
            JobObjects::*,
            Pipes::CreatePipe,
            ProcessStatus::{
                GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
            },
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            SystemServices::{SE_GROUP_ENABLED, SE_GROUP_INTEGRITY},
            Threading::*,
        },
    },
    core::{BOOL, HSTRING, PCWSTR, PWSTR},
};

/// How containers show up in Windows' own lists.
const CONTAINER_TITLE: &str = "Sumiya extension";
/// Files every worker may read carry this capability in their access list.
const CAPABILITY: &str = "sumiyaExtensionHost";
/// Outgoing connections to the internet, and to servers in the reader's own network.
const INTERNET: &str = "S-1-15-3-1";
const PRIVATE_NETWORK: &str = "S-1-15-3-3";
const LOW_INTEGRITY: &str = "S-1-16-4096";

/// How a worker is kept from the rest of the computer. Every level also puts it in a
/// job: a memory limit, no child process, no clipboard, desktop or handles of others,
/// and an end together with the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Isolation {
    /// The job alone. The worker can read and write what the user can.
    Job,
    /// Writes only in its own folder, no privileges. Still reads the user's files.
    LowIntegrity,
    /// An AppContainer: sees its own folder and the runtime, nothing else of the user.
    /// No connections to this computer itself.
    Container,
}

fn os(e: windows::core::Error, what: &'static str) -> Error {
    let kind = if e.code() == windows::Win32::Foundation::E_ACCESSDENIED {
        ErrorKind::Permission
    } else {
        ErrorKind::Worker
    };
    Error::from_cause(kind, e).context(what)
}
fn status(code: WIN32_ERROR, what: &'static str) -> Result<()> {
    code.ok().map_err(|e| os(e, what))
}
fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// A security identifier, freed the way it was made.
struct Sid {
    raw: PSID,
    local: bool,
}
impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: `raw` came from the function that pairs with each way of freeing.
        unsafe {
            if self.local {
                LocalFree(Some(HLOCAL(self.raw.0)));
            } else {
                FreeSid(self.raw);
            }
        }
    }
}
impl Sid {
    fn parse(text: &str) -> Result<Self> {
        let mut raw = PSID::default();
        // SAFETY: the string outlives the call; the result is freed by `Drop`.
        unsafe { ConvertStringSidToSidW(&HSTRING::from(text), &mut raw) }
            .map_err(|e| os(e, "security identifier"))?;
        Ok(Self { raw, local: true })
    }
    fn container(name: &str) -> Result<Self> {
        // SAFETY: the string outlives the call; the result is freed by `Drop`.
        let raw = unsafe { DeriveAppContainerSidFromAppContainerName(&HSTRING::from(name)) }
            .map_err(|e| os(e, "container identifier"))?;
        Ok(Self { raw, local: false })
    }
    fn capability(name: &str) -> Result<Self> {
        let (mut groups, mut sids) = (null_mut(), null_mut());
        let (mut group_count, mut count) = (0, 0);
        // SAFETY: the four results are arrays of identifiers. Everything but the
        // identifier kept here is freed at once, with the function the API asks for.
        unsafe {
            DeriveCapabilitySidsFromName(
                &HSTRING::from(name),
                &mut groups,
                &mut group_count,
                &mut sids,
                &mut count,
            )
            .map_err(|e| os(e, "capability identifier"))?;
            for i in 0..group_count as usize {
                LocalFree(Some(HLOCAL((*groups.add(i)).0)));
            }
            LocalFree(Some(HLOCAL(groups.cast())));
            let raw = (count > 0).then(|| *sids);
            LocalFree(Some(HLOCAL(sids.cast())));
            raw.map(|raw| Self { raw, local: true })
                .or_kind(ErrorKind::Worker, "no capability identifier")
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    Full,
}

/// Add one entry to the access list of a file, or of a folder and what it holds.
fn grant(path: &Path, sid: &Sid, access: Access) -> Result<()> {
    let name = HSTRING::from(path.as_os_str());
    let mut old: *mut ACL = null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let rights = match access {
        Access::Read => FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
        Access::Full => {
            FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0 | FILE_GENERIC_EXECUTE.0 | DELETE.0
        }
    };
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: rights,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: if path.is_dir() {
            CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE
        } else {
            NO_INHERITANCE
        },
        Trustee: TRUSTEE_W {
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: PWSTR(sid.raw.0.cast()),
            ..Default::default()
        },
    };
    // SAFETY: `old` points into `descriptor`, which is freed only after its last use, and
    // `new` is freed after the call that copies it. `sid` outlives both calls.
    unsafe {
        status(
            GetNamedSecurityInfoW(
                &name,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut old),
                None,
                &mut descriptor,
            ),
            "reading an access list",
        )?;
        let mut new: *mut ACL = null_mut();
        let done = status(
            SetEntriesInAclW(Some(&[entry]), Some(old), &mut new),
            "extending an access list",
        )
        .and_then(|()| {
            status(
                SetNamedSecurityInfoW(
                    &name,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    Some(new),
                    None,
                ),
                "writing an access list",
            )
        });
        LocalFree(Some(HLOCAL(new.cast())));
        LocalFree(Some(HLOCAL(descriptor.0)));
        done
    }
}

/// Let processes of low integrity write in a folder.
fn label_low(path: &Path) -> Result<()> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the list `acl` belongs to `descriptor`, freed after its last use.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from("S:(ML;OICI;NW;;;LW)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .map_err(|e| os(e, "integrity label"))?;
        let (mut present, mut defaulted) = (BOOL::default(), BOOL::default());
        let mut acl: *mut ACL = null_mut();
        let done = GetSecurityDescriptorSacl(descriptor, &mut present, &mut acl, &mut defaulted)
            .map_err(|e| os(e, "integrity label"))
            .and_then(|()| {
                status(
                    SetNamedSecurityInfoW(
                        &HSTRING::from(path.as_os_str()),
                        SE_FILE_OBJECT,
                        LABEL_SECURITY_INFORMATION,
                        None,
                        None,
                        None,
                        Some(acl),
                    ),
                    "labelling a folder",
                )
            });
        LocalFree(Some(HLOCAL(descriptor.0)));
        done
    }
}

/// Let every worker read these files and folders. Needed once per installation.
pub(crate) fn share_with_workers(paths: &[&Path]) -> Result<()> {
    let sid = Sid::capability(CAPABILITY)?;
    paths.iter().try_for_each(|p| grant(p, &sid, Access::Read))
}
/// Windows starts a container only if it knows its name. The entry also owns a small
/// folder under `%LOCALAPPDATA%\Packages`, which stays empty.
fn register(container: &str) -> Result<()> {
    let title = HSTRING::from(CONTAINER_TITLE);
    // SAFETY: the strings outlive the call; the identifier it returns is freed.
    let made = unsafe {
        CreateAppContainerProfile(&HSTRING::from(container), &title, &title, None).map(|sid| {
            drop(Sid {
                raw: sid,
                local: false,
            })
        })
    };
    match made {
        Err(e) if e.code() != ERROR_ALREADY_EXISTS.to_hresult() => {
            Err(os(e, "registering a container"))
        }
        _ => Ok(()),
    }
}
/// Forget a container, when its package is removed.
pub(crate) fn unregister(container: &str) {
    // SAFETY: the string outlives the call.
    if let Err(e) = unsafe { DeleteAppContainerProfile(&HSTRING::from(container)) } {
        tracing::debug!(container, "container kept: {e}");
    }
}
/// Give the folder of a package to its worker. Containers get it through a capability of
/// the same name that only they are started with. Naming the container itself in the
/// access list would work too, but Windows then hides the files from processes of low
/// integrity, and a package may change from one to the other.
pub(crate) fn hand_over(folder: &Path, container: &str, isolation: Isolation) -> Result<()> {
    match isolation {
        Isolation::Job => Ok(()),
        Isolation::LowIntegrity => label_low(folder),
        Isolation::Container => {
            register(container)?;
            grant(folder, &Sid::capability(container)?, Access::Full)
        }
    }
}
/// Let one worker read one file.
pub(crate) fn show(file: &Path, container: &str) -> Result<()> {
    grant(file, &Sid::capability(container)?, Access::Read)
}

/// Both ends of an anonymous pipe: (read, write).
pub(crate) fn pipe() -> Result<(File, File)> {
    let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
    // SAFETY: on success both handles are new and owned by the two files.
    unsafe {
        CreatePipe(&mut read, &mut write, None, 1 << 18).map_err(|e| os(e, "creating a pipe"))?;
        Ok((
            File::from_raw_handle(read.0),
            File::from_raw_handle(write.0),
        ))
    }
}
/// Take over a pipe end the parent process passed by number.
pub(crate) fn adopt(number: usize) -> Result<File> {
    ensure!(number != 0, Invalid, "missing pipe");
    // SAFETY: the number was written on the command line by `spawn` for a handle placed
    // in the inheritance list of this process, and each is adopted once by `worker_main`.
    let file = unsafe { File::from_raw_handle(number as *mut c_void) };
    // Fails right away if the number does not name a handle of this process.
    file.metadata()
        .map(|_| ())
        .or_else(|e| {
            // Pipes have no metadata: only an invalid handle is a problem.
            const ERROR_INVALID_HANDLE: i32 = 6;
            if e.raw_os_error() == Some(ERROR_INVALID_HANDLE) {
                Err(e)
            } else {
                Ok(())
            }
        })
        .or_kind(ErrorKind::Invalid, "the pipe was not inherited")?;
    Ok(file)
}

pub(crate) struct Spawn<'a> {
    pub program: &'a Path,
    pub args: &'a [OsString],
    pub env: &'a BTreeMap<OsString, OsString>,
    pub folder: &'a Path,
    /// The worker's ends of the pipes. Their numbers become the last two arguments.
    pub pipes: [&'a File; 2],
    pub isolation: Isolation,
    pub container: &'a str,
    pub memory: u64,
    /// Leave the processor to everyone else.
    pub background: bool,
}

pub(crate) struct Process {
    process: OwnedHandle,
    // Closing the last handle of the job ends the process.
    job: OwnedHandle,
    pub id: u32,
}

/// Quote one argument the way the C runtime and Rust read it back.
fn quote(arg: &OsStr, line: &mut Vec<u16>) {
    let raw: Vec<u16> = arg.encode_wide().collect();
    let plain = !raw.is_empty() && !raw.iter().any(|c| [32, 9, 34].contains(c));
    if plain {
        line.extend(raw);
        return;
    }
    line.push(34);
    let mut slashes = 0;
    for c in raw {
        if c == 92 {
            slashes += 1;
        } else {
            if c == 34 {
                line.extend(std::iter::repeat_n(92, slashes + 1));
            }
            slashes = 0;
        }
        line.push(c);
    }
    line.extend(std::iter::repeat_n(92, slashes));
    line.push(34);
}

struct Attributes {
    // `usize` keeps the opaque block aligned.
    block: Vec<usize>,
}
impl Attributes {
    fn new(count: u32) -> Result<Self> {
        let mut size = 0;
        // SAFETY: the first call only asks for the size, the second writes that much.
        unsafe {
            let _ = InitializeProcThreadAttributeList(None, count, None, &mut size);
            let mut block = vec![0; size.div_ceil(size_of::<usize>())];
            InitializeProcThreadAttributeList(
                Some(LPPROC_THREAD_ATTRIBUTE_LIST(block.as_mut_ptr().cast())),
                count,
                None,
                &mut size,
            )
            .map_err(|e| os(e, "process attributes"))?;
            Ok(Self { block })
        }
    }
    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.block.as_mut_ptr().cast())
    }
    /// `value` must stay alive and in place until the process has been created.
    fn set<T: ?Sized>(&mut self, attribute: u32, value: &T) -> Result<()> {
        // SAFETY: the list was initialised for at least as many attributes as `spawn`
        // sets, and `spawn` keeps every value on its stack past `CreateProcess`.
        unsafe {
            UpdateProcThreadAttribute(
                self.list(),
                0,
                attribute as usize,
                Some(std::ptr::from_ref(value).cast()),
                size_of_val(value),
                None,
                None,
            )
        }
        .map_err(|e| os(e, "process attributes"))
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was initialised in `new` and is not used afterwards.
        unsafe { DeleteProcThreadAttributeList(self.list()) }
    }
}

fn job(memory: u64) -> Result<OwnedHandle> {
    // SAFETY: the structures are complete and outlive the calls; the new handle has one
    // owner.
    unsafe {
        let raw = CreateJobObjectW(None, PCWSTR(null())).map_err(|e| os(e, "creating a job"))?;
        let job = OwnedHandle::from_raw_handle(raw.0);
        let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                    | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                    | JOB_OBJECT_LIMIT_PROCESS_MEMORY
                    | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
                ActiveProcessLimit: 1,
                ..Default::default()
            },
            ProcessMemoryLimit: memory as usize,
            ..Default::default()
        };
        SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        )
        .map_err(|e| os(e, "limiting a job"))?;
        let screen = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                | JOB_OBJECT_UILIMIT_EXITWINDOWS
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_HANDLES
                | JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
        };
        SetInformationJobObject(
            raw,
            JobObjectBasicUIRestrictions,
            std::ptr::from_ref(&screen).cast(),
            size_of_val(&screen) as u32,
        )
        .map_err(|e| os(e, "limiting a job"))?;
        Ok(job)
    }
}

/// The user's own token without privileges and with low integrity.
fn low_token() -> Result<OwnedHandle> {
    // SAFETY: each handle gets one owner as soon as it exists; `label` and the
    // identifier it points to outlive the call that reads them.
    unsafe {
        let mut own = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own)
            .map_err(|e| os(e, "opening the token"))?;
        let own = OwnedHandle::from_raw_handle(own.0);
        let mut low = HANDLE::default();
        CreateRestrictedToken(
            HANDLE(own.as_raw_handle()),
            DISABLE_MAX_PRIVILEGE,
            None,
            None,
            None,
            &mut low,
        )
        .map_err(|e| os(e, "restricting the token"))?;
        let low = OwnedHandle::from_raw_handle(low.0);
        let sid = Sid::parse(LOW_INTEGRITY)?;
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: sid.raw,
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        SetTokenInformation(
            HANDLE(low.as_raw_handle()),
            TokenIntegrityLevel,
            std::ptr::from_ref(&label).cast(),
            size_of_val(&label) as u32,
        )
        .map_err(|e| os(e, "lowering the token"))?;
        Ok(low)
    }
}

pub(crate) fn spawn(s: &Spawn<'_>) -> Result<Process> {
    let nul = File::options()
        .read(true)
        .write(true)
        .open("NUL")
        .or_kind(ErrorKind::Worker, "opening the null device")?;
    let inherited = [s.pipes[0], s.pipes[1], &nul].map(|f| HANDLE(f.as_raw_handle()));
    for handle in inherited {
        // SAFETY: the handles belong to files borrowed for the whole call.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
            .map_err(|e| os(e, "sharing a pipe"))?;
    }
    let mut line = Vec::new();
    quote(s.program.as_os_str(), &mut line);
    let numbers =
        [s.pipes[0], s.pipes[1]].map(|f| OsString::from((f.as_raw_handle() as usize).to_string()));
    for arg in s.args.iter().chain(&numbers) {
        line.push(32);
        quote(arg, &mut line);
    }
    line.push(0);
    let mut env = Vec::new();
    for (name, value) in s.env {
        env.extend(name.encode_wide());
        env.push(61);
        env.extend(value.encode_wide());
        env.push(0);
    }
    env.push(0);

    let job = job(s.memory)?;
    let jobs = [HANDLE(job.as_raw_handle())];
    let no_children = 1u32; // PROCESS_CREATION_CHILD_PROCESS_RESTRICTED
    let sids = if s.isolation == Isolation::Container {
        Some((
            Sid::container(s.container)?,
            [
                Sid::parse(INTERNET)?,
                Sid::parse(PRIVATE_NETWORK)?,
                Sid::capability(CAPABILITY)?,
                Sid::capability(s.container)?,
            ],
        ))
    } else {
        None
    };
    let mut capabilities = sids.as_ref().map(|(_, list)| {
        list.each_ref().map(|sid| SID_AND_ATTRIBUTES {
            Sid: sid.raw,
            Attributes: SE_GROUP_ENABLED as u32,
        })
    });
    let security = match (&sids, &mut capabilities) {
        (Some((container, _)), Some(list)) => Some(SECURITY_CAPABILITIES {
            AppContainerSid: container.raw,
            Capabilities: list.as_mut_ptr(),
            CapabilityCount: list.len() as u32,
            Reserved: 0,
        }),
        _ => None,
    };
    let mut attributes = Attributes::new(4)?;
    attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &inherited)?;
    attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
    attributes.set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &no_children)?;
    if let Some(security) = &security {
        attributes.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, security)?;
    }
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: inherited[2],
            hStdOutput: inherited[2],
            hStdError: inherited[2],
            ..Default::default()
        },
        lpAttributeList: attributes.list(),
    };
    let token = if s.isolation == Isolation::LowIntegrity {
        Some(low_token()?)
    } else {
        None
    };
    let program = wide(s.program.as_os_str());
    let folder = wide(s.folder.as_os_str());
    // Without a console: opening one would take a second process.
    let mut flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS;
    if s.background {
        flags |= BELOW_NORMAL_PRIORITY_CLASS;
    }
    let mut made = PROCESS_INFORMATION::default();
    // SAFETY: every pointer refers to a local that outlives the call: the strings end in
    // zero, the command line is writable, the attribute values are still in place. The
    // two handles it returns get one owner or are closed.
    unsafe {
        let info = std::ptr::from_ref(&startup).cast();
        match &token {
            Some(token) => CreateProcessAsUserW(
                Some(HANDLE(token.as_raw_handle())),
                PCWSTR(program.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                true,
                flags,
                Some(env.as_ptr().cast()),
                PCWSTR(folder.as_ptr()),
                info,
                &mut made,
            ),
            None => CreateProcessW(
                PCWSTR(program.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                true,
                flags,
                Some(env.as_ptr().cast()),
                PCWSTR(folder.as_ptr()),
                info,
                &mut made,
            ),
        }
        .map_err(|e| os(e, "starting the extension process"))?;
        let _ = CloseHandle(made.hThread);
        Ok(Process {
            process: OwnedHandle::from_raw_handle(made.hProcess.0),
            job,
            id: made.dwProcessId,
        })
    }
}

impl Process {
    fn raw(&self) -> HANDLE {
        HANDLE(self.process.as_raw_handle())
    }
    pub fn kill(&self) {
        // SAFETY: the job handle is owned by `self`.
        let _ = unsafe { TerminateJobObject(HANDLE(self.job.as_raw_handle()), 1) };
    }
    /// The exit code, once the process has ended or if it ends within `limit`.
    pub fn wait(&self, limit: Duration) -> Option<u32> {
        let mut code = 0;
        // SAFETY: the process handle is owned by `self`.
        unsafe {
            (WaitForSingleObject(self.raw(), limit.as_millis().min(1 << 30) as u32)
                == WAIT_OBJECT_0
                && GetExitCodeProcess(self.raw(), &mut code).is_ok())
            .then_some(code)
        }
    }
    /// Bytes: the working set, and everything it has asked for that needs backing.
    pub fn memory(&self) -> (u64, u64) {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        // SAFETY: the extended structure starts with the plain one and its size is given.
        let done = unsafe {
            GetProcessMemoryInfo(
                self.raw(),
                std::ptr::from_mut(&mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
                size_of_val(&counters) as u32,
            )
        };
        if done.is_ok() {
            (counters.WorkingSetSize as u64, counters.PrivateUsage as u64)
        } else {
            (0, 0)
        }
    }
}

/// Bytes of memory of this computer: (all, free right now).
pub(crate) fn machine_memory() -> (u64, u64) {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure carries its own size, as the call wants.
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok() {
        (status.ullTotalPhys, status.ullAvailPhys)
    } else {
        (0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_survive_quoting() {
        let mut line = Vec::new();
        for arg in ["a b", "", r#"say "hi""#, r"C:\dir\", r"C:\my dir\"] {
            quote(OsStr::new(arg), &mut line);
            line.push(32);
        }
        assert_eq!(
            String::from_utf16(&line).unwrap(),
            r#""a b" "" "say \"hi\"" C:\dir\ "C:\my dir\\" "#
        );
    }
    #[test]
    fn a_pipe_carries_bytes_and_ends() {
        use std::io::{Read, Write};
        let (mut read, mut write) = pipe().unwrap();
        write.write_all(b"ciao").unwrap();
        drop(write);
        let mut text = String::new();
        read.read_to_string(&mut text).unwrap();
        assert_eq!(text, "ciao");
        assert!(machine_memory().0 > 1 << 30);
    }

    #[test]
    fn a_container_sees_only_what_it_is_given() {
        let dir = tempfile::tempdir().unwrap();
        let name = "Sumiya.Test.Container";
        let given = dir.path().join("given");
        std::fs::create_dir(&given).unwrap();
        std::fs::write(given.join("before.txt"), "hello").unwrap();
        for isolation in [Isolation::LowIntegrity, Isolation::Container] {
            hand_over(&given, name, isolation).unwrap();
        }
        std::fs::write(given.join("after.txt"), "hello").unwrap();
        std::fs::write(dir.path().join("private.txt"), "hello").unwrap();
        let finds = |file: &str, isolation| {
            let windows = std::env::var_os("SystemRoot").unwrap();
            let system = Path::new(&windows).join("System32");
            let (a, b) = pipe().unwrap();
            let env = ["SystemRoot", "LOCALAPPDATA"]
                .map(|n| (n.into(), std::env::var_os(n).unwrap()))
                .into();
            let process = spawn(&Spawn {
                program: &system.join("findstr.exe"),
                args: &["hello".into(), dir.path().join(file).into()],
                env: &env,
                folder: &system,
                pipes: [&a, &b],
                isolation,
                container: name,
                memory: 1 << 30,
                background: false,
            });
            process.unwrap().wait(Duration::from_secs(10)).unwrap() == 0
        };
        for file in [r"given\before.txt", r"given\after.txt"] {
            for isolation in [
                Isolation::Job,
                Isolation::LowIntegrity,
                Isolation::Container,
            ] {
                assert!(finds(file, isolation), "{file} {isolation:?}");
            }
        }
        assert!(finds("private.txt", Isolation::LowIntegrity));
        assert!(!finds("private.txt", Isolation::Container));
        unregister(name);
    }
}
