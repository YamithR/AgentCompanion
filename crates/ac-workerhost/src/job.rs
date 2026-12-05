//! Job Object único del proceso anfitrión con `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
//!
//! El handle no se cierra nunca: lo cierra el sistema cuando termina el anfitrión (incluso si se cuelga o
//! lo matan), y entonces Windows mata a todos los procesos del job.

#[cfg(windows)]
mod imp {
    use std::os::windows::io::RawHandle;
    use std::sync::OnceLock;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows::core::PCWSTR;

    /// Handle del job como entero (`HANDLE` no es `Send`); `None` si no se pudo crear.
    static JOB: OnceLock<Option<isize>> = OnceLock::new();

    fn create() -> Option<isize> {
        // SAFETY: llamadas Win32 con argumentos válidos; `info` vive durante la llamada.
        unsafe {
            let job = match CreateJobObjectW(None, PCWSTR::null()) {
                Ok(h) => h,
                Err(e) => {
                    tracing::warn!("CreateJobObjectW: {e}");
                    return None;
                }
            };
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if let Err(e) = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) {
                tracing::warn!("SetInformationJobObject: {e}");
                return None;
            }
            Some(job.0 as isize)
        }
    }

    /// Asigna el proceso al job (lo crea la primera vez). Devuelve `false` si no se pudo.
    pub fn assign(process: RawHandle) -> bool {
        let Some(job) = *JOB.get_or_init(create) else {
            return false;
        };
        // SAFETY: `job` es un handle válido que nunca se cierra; `process` lo da el `Child` vivo.
        match unsafe { AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(process)) } {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("AssignProcessToJobObject: {e}");
                false
            }
        }
    }

    /// `true` si el proceso pertenece al job del anfitrión (para pruebas/diagnóstico).
    pub fn contains(process: RawHandle) -> bool {
        use windows::Win32::System::JobObjects::IsProcessInJob;
        let Some(Some(job)) = JOB.get().copied() else {
            return false;
        };
        let mut result = windows::core::BOOL(0);
        // SAFETY: handles válidos; `result` es un puntero de salida válido.
        unsafe { IsProcessInJob(HANDLE(process), Some(HANDLE(job as *mut _)), &mut result) }.is_ok() && result.as_bool()
    }
}

#[cfg(windows)]
pub use imp::{assign, contains};
