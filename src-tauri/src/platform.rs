use std::{io, net::SocketAddrV4, path::Path, process::Command};

pub const NGINX: &str = if cfg!(windows) { "nginx.exe" } else { "nginx" };

pub fn command(executable: &Path, directory: &Path) -> Command {
    let mut command = Command::new(executable);
    command.current_dir(directory);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

pub fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

#[cfg(windows)]
pub use windows::Process;
#[cfg(unix)]
pub use unix::Process;

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        mem,
        os::windows::{
            ffi::OsStrExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, WAIT_OBJECT_0, WAIT_TIMEOUT},
        NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER},
        Networking::WinSock::AF_INET,
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                JobObjectBasicProcessIdList, QueryInformationJobObject, SetInformationJobObject,
                TerminateJobObject,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            },
            Threading::{
                CreateProcessW, OpenEventW, ResumeThread, SetEvent, TerminateProcess,
                WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, PROCESS_INFORMATION,
                STARTUPINFOW,
            },
        },
    };

    pub struct Process {
        handle: OwnedHandle,
        pub id: u32,
        job: Option<OwnedHandle>,
    }

    impl Process {
        pub fn start(executable: &Path, directory: &Path, config: &str) -> io::Result<Self> {
            let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = unsafe { OwnedHandle::from_raw_handle(job) };
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if unsafe {
                SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation, ptr::from_ref(&limits).cast(), mem::size_of_val(&limits) as u32)
            } == 0 {
                return Err(io::Error::last_os_error());
            }

            let image: Vec<u16> = executable.as_os_str().encode_wide().chain([0]).collect();
            let cwd: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
            let mut args: Vec<u16> = std::iter::once(b'"' as u16)
                .chain(executable.as_os_str().encode_wide())
                .chain(format!("\" -p ./ -c {config}").encode_utf16())
                .chain([0]).collect();
            let startup = STARTUPINFOW { cb: mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
            let mut information = PROCESS_INFORMATION::default();
            if unsafe {
                CreateProcessW(image.as_ptr(), args.as_mut_ptr(), ptr::null(), ptr::null(), 0,
                    CREATE_SUSPENDED | CREATE_NO_WINDOW, ptr::null(), cwd.as_ptr(), &startup, &mut information)
            } == 0 {
                return Err(io::Error::last_os_error());
            }
            let handle = unsafe { OwnedHandle::from_raw_handle(information.hProcess) };
            let thread = unsafe { OwnedHandle::from_raw_handle(information.hThread) };
            if unsafe { AssignProcessToJobObject(job.as_raw_handle(), handle.as_raw_handle()) } == 0 {
                let error = io::Error::last_os_error();
                unsafe { TerminateProcess(handle.as_raw_handle(), 1) };
                return Err(error);
            }
            if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { handle, id: information.dwProcessId, job: Some(job) })
        }

        pub fn running(&mut self) -> bool {
            unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_TIMEOUT }
        }

        pub fn signal(&self, action: &str) -> io::Result<()> {
            if unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_OBJECT_0 } {
                return Err(io::Error::new(io::ErrorKind::NotFound, "Nginx 已退出。"));
            }
            let name: Vec<u16> = format!("Global\\ngx_{action}_{}", self.id).encode_utf16().chain([0]).collect();
            let event = unsafe { OpenEventW(2, 0, name.as_ptr()) };
            if event.is_null() {
                return Err(io::Error::last_os_error());
            }
            let event = unsafe { OwnedHandle::from_raw_handle(event) };
            if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn terminate(&mut self) -> io::Result<()> {
            if !self.running() {
                return Ok(());
            }
            let job = self.job.as_ref().ok_or_else(|| io::Error::other("Nginx 进程组已关闭。"))?;
            if unsafe { TerminateJobObject(job.as_raw_handle(), 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let status = unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 4500) };
            if status != WAIT_OBJECT_0 {
                return Err(if status == WAIT_TIMEOUT {
                    io::Error::new(io::ErrorKind::TimedOut, "Nginx 进程组仍未退出。")
                } else {
                    io::Error::last_os_error()
                });
            }
            drop(self.job.take());
            Ok(())
        }

        pub fn owns_listener(&self, address: SocketAddrV4) -> io::Result<bool> {
            let job = self.job.as_ref().ok_or_else(|| io::Error::other("Nginx 进程组已关闭。"))?;
            let mut contents = [0_usize; 40];
            if unsafe {
                QueryInformationJobObject(job.as_raw_handle(), JobObjectBasicProcessIdList,
                    contents.as_mut_ptr().cast(), mem::size_of_val(&contents) as u32, ptr::null_mut())
            } == 0 {
                return Err(io::Error::last_os_error());
            }
            let count = (contents[0] >> 32) & 0xffff_ffff;
            let pids = contents.get(1..1 + count).ok_or_else(|| io::Error::other("进程组数据不完整。"))?;
            let mut size = 0_u32;
            let status = unsafe {
                GetExtendedTcpTable(ptr::null_mut(), &mut size, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_LISTENER, 0)
            };
            if status != ERROR_INSUFFICIENT_BUFFER {
                return Err(io::Error::from_raw_os_error(status as i32));
            }
            let mut words = vec![0_u32; (size as usize).div_ceil(mem::size_of::<u32>())];
            let status = unsafe {
                GetExtendedTcpTable(words.as_mut_ptr().cast(), &mut size, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_LISTENER, 0)
            };
            if status != 0 {
                return Err(io::Error::from_raw_os_error(status as i32));
            }
            let count = words[0] as usize;
            if count > (words.len() - 1) * mem::size_of::<u32>() / mem::size_of::<MIB_TCPROW_OWNER_PID>() {
                return Err(io::Error::other("监听端口数据不完整。"));
            }
            let rows = unsafe { std::slice::from_raw_parts(words[1..].as_ptr().cast::<MIB_TCPROW_OWNER_PID>(), count) };
            Ok(rows.iter().any(|row| {
                u16::from_be(row.dwLocalPort as u16) == address.port()
                    && row.dwLocalAddr.to_ne_bytes() == address.ip().octets()
                    && pids.contains(&(row.dwOwningPid as usize))
            }))
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            if self.running() {
                if let Some(job) = self.job.as_ref() {
                    let _ = unsafe { TerminateJobObject(job.as_raw_handle(), 1) };
                    let _ = unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 4500) };
                }
            }
            drop(self.job.take());
        }
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::process::{Child, Stdio};

    pub struct Process {
        child: Child,
        pub id: u32,
    }

    impl Process {
        pub fn start(executable: &Path, directory: &Path, config: &str) -> io::Result<Self> {
            let child = command(executable, directory).args(["-p", "./", "-c", config])
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
            let id = child.id();
            Ok(Self { child, id })
        }

        pub fn running(&mut self) -> bool {
            matches!(self.child.try_wait(), Ok(None))
        }

        pub fn signal(&self, action: &str) -> io::Result<()> {
            let signal = if action == "quit" { libc::SIGQUIT } else { libc::SIGHUP };
            if unsafe { libc::kill(self.id as i32, signal) } == -1 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }

        pub fn terminate(&mut self) -> io::Result<()> {
            if self.child.try_wait()?.is_some() {
                return Ok(());
            }
            self.child.kill()?;
            self.child.wait()?;
            Ok(())
        }

        pub fn owns_listener(&self, address: SocketAddrV4) -> io::Result<bool> {
            if std::net::TcpListener::bind((*address.ip(), 0))
                .is_err_and(|error| error.kind() == io::ErrorKind::AddrNotAvailable)
            {
                return Ok(false);
            }
            Ok(!crate::server::address_free(address))
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
