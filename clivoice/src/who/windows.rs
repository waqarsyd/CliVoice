use std::{
    fs::File,
    io::{ErrorKind, Read},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
};

use anyhow::{Result, ensure};
use windows::{
    Win32::{
        Foundation::{GENERIC_WRITE, HANDLE, HLOCAL, LocalFree},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            DACL_SECURITY_INFORMATION, EqualSid, GetSecurityDescriptorControl, GetTokenInformation,
            OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
            SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
    core::{PCWSTR, PWSTR},
};

struct LocalAllocation(HLOCAL);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // The security APIs allocate these buffers with LocalAlloc.
        unsafe { LocalFree(Some(self.0)) };
    }
}

fn with_user_sid<T>(call: impl FnOnce(PSID) -> Result<T>) -> Result<T> {
    let mut token = HANDLE::default();
    // Safety: the pseudo handle identifies this process and token is a writable output.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)? };
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let handle = HANDLE(token.as_raw_handle());

    let mut size = 0;
    // The first call reports the size needed for TOKEN_USER and its SID.
    let _ = unsafe { GetTokenInformation(handle, TokenUser, None, 0, &mut size) };
    ensure!(
        size as usize >= size_of::<TOKEN_USER>(),
        "Could not read the current Windows user"
    );
    let mut buffer = vec![0_usize; (size as usize).div_ceil(size_of::<usize>())];
    // Safety: the buffer is aligned and has at least size writable bytes.
    unsafe {
        GetTokenInformation(
            handle,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &mut size,
        )?
    };
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    call(user.User.Sid)
}

/// Open an old print only when its Windows owner is the current account.
pub(super) fn read_owned(path: &Path) -> Result<Option<String>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // Safety: the file handle stays open and both output pointers refer to live locals.
    unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
        .ok()?
    };
    let _descriptor = LocalAllocation(HLOCAL(descriptor.0));
    if !with_user_sid(|user| Ok(unsafe { EqualSid(owner, user) }.is_ok()))? {
        return Ok(None);
    }
    let mut contents = String::new();
    file.read_to_string(&mut contents)?;
    Ok(Some(contents))
}

/// Create the temporary file with its final permissions before writing a print.
pub(super) fn create_private(path: &Path) -> Result<File> {
    let sid = with_user_sid(|user| {
        let mut text = PWSTR::null();
        // Safety: the current-user SID remains live and text receives an allocated string.
        unsafe { ConvertSidToStringSidW(user, &mut text)? };
        let _text = LocalAllocation(HLOCAL(text.0.cast()));
        Ok(unsafe { text.to_string()? })
    })?;
    let permissions: Vec<_> = format!("D:P(A;;FA;;;{sid})(A;;FA;;;SY)\0")
        .encode_utf16()
        .collect();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // Safety: permissions is null-terminated and the descriptor output is valid.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(permissions.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?
    };
    let _descriptor = LocalAllocation(HLOCAL(descriptor.0));
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        ..Default::default()
    };
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    ensure!(
        !name[..name.len() - 1].contains(&0),
        "The voice print path contains a null character"
    );
    // Safety: the path and security descriptor both outlive the call.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            Some(&attributes),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )?
    };
    let file = unsafe { File::from_raw_handle(handle.0) };
    if let Err(error) = verify_protected(&file) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(error);
    }
    Ok(file)
}

fn verify_protected(file: &File) -> Result<()> {
    let mut dacl = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // Safety: the opened file and output pointers remain valid throughout the call.
    unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor),
        )
        .ok()?
    };
    let _descriptor = LocalAllocation(HLOCAL(descriptor.0));
    let (mut control, mut revision) = (0, 0);
    // Safety: the descriptor is owned by _descriptor and both outputs are live.
    unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision)? };
    ensure!(
        !dacl.is_null() && control & SE_DACL_PROTECTED.0 != 0,
        "The voice print location does not preserve private Windows permissions"
    );
    Ok(())
}
