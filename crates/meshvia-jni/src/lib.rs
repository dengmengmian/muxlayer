//! Android JNI bridge. Kotlin owns the VpnService and packet pump; Rust owns
//! the shared Mesh core. All JNI entry points catch panics and return typed
//! errors rather than unwinding across the FFI boundary.
//!
//! Kotlin class: `com.meshvia.core.MeshViaCore` (object, all methods static).
//! Library: `libmeshvia_jni.so`.

use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
use jni::sys::{jint, jlong, jstring};
use jni::{JNIEnv, JavaVM};
use meshvia_ffi::{
    Engine, FFI_ERR_BUFFER, FFI_ERR_INTERNAL, FFI_ERR_INVALID, FFI_ERR_NULL, FFI_OK,
};
use meshvia_platform::{PlatformResult, RawSocketHandle, SocketProtector};
use meshvia_types::{ErrorCode, IpFamily, MeshError, NetworkChangeKind};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, OnceLock};

static GLOBAL_ERROR: OnceLock<Mutex<Option<MeshError>>> = OnceLock::new();

struct JniSocketProtector {
    vm: JavaVM,
    object: GlobalRef,
}

impl std::fmt::Debug for JniSocketProtector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JniSocketProtector")
    }
}

impl SocketProtector for JniSocketProtector {
    fn protect(&self, handle: RawSocketHandle) -> PlatformResult<()> {
        let mut env = self.vm.attach_current_thread().map_err(|error| {
            MeshError::with_context(ErrorCode::SocketFactoryFailed, error.to_string())
        })?;
        let result = env
            .call_method(
                self.object.as_obj(),
                "protect",
                "(I)Z",
                &[JValue::Int(handle as jint)],
            )
            .map_err(|error| {
                MeshError::with_context(ErrorCode::SocketFactoryFailed, error.to_string())
            })?;
        let protected = result.z().unwrap_or(false);
        if protected {
            Ok(())
        } else {
            Err(MeshError::with_context(
                ErrorCode::SocketFactoryFailed,
                "VpnService.protect returned false",
            ))
        }
    }
}

fn global_error() -> &'static Mutex<Option<MeshError>> {
    GLOBAL_ERROR.get_or_init(|| Mutex::new(None))
}

fn set_global_error(error: MeshError) {
    *global_error()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error);
}

fn engine_from_handle(handle: jlong) -> Option<&'static Engine> {
    if handle == 0 {
        return None;
    }
    // SAFETY: Kotlin receives this value only from nativeCreate and must not use
    // it after nativeDestroy. JNI calls are serialized per engine by the Kotlin
    // service lifecycle.
    unsafe { ((handle as usize) as *const Engine).as_ref() }
}

fn json_string(env: &mut JNIEnv, value: &impl serde::Serialize) -> jstring {
    match serde_json::to_string(value) {
        Ok(json) => match env.new_string(json) {
            Ok(string) => string.into_raw(),
            Err(_) => std::ptr::null_mut(),
        },
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeAbiVersion(
    _env: JNIEnv,
    _class: JClass,
) -> jint {
    jint::try_from(meshvia_ffi::FFI_ABI_VERSION).unwrap_or(0)
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeInfo(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        json_string(&mut env, &meshvia_ffi::engine_info())
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeCreate(
    mut env: JNIEnv,
    _class: JClass,
    config: JString,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        let config = match env.get_string(&config) {
            Ok(value) => String::from(value),
            Err(_) => {
                set_global_error(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "config is not a valid Java string",
                ));
                return 0;
            }
        };
        match Engine::new(config.as_bytes()) {
            Ok(engine) => Box::into_raw(Box::new(engine)) as usize as jlong,
            Err(error) => {
                set_global_error(error);
                0
            }
        }
    }))
    .unwrap_or_else(|_| {
        set_global_error(MeshError::new(ErrorCode::PanicIsolated));
        0
    })
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeTakeGlobalError(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let error = global_error()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        match error {
            Some(error) => json_string(&mut env, &error),
            None => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeStart(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine_from_handle(handle) else {
            return FFI_ERR_NULL;
        };
        match engine.start() {
            Ok(_) => FFI_OK,
            Err(error) => ffi_error_code(&error),
        }
    }))
    .unwrap_or(FFI_ERR_INTERNAL)
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeStop(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine_from_handle(handle) else {
            return FFI_ERR_NULL;
        };
        match engine.stop() {
            Ok(()) => FFI_OK,
            Err(error) => ffi_error_code(&error),
        }
    }))
    .unwrap_or(FFI_ERR_INTERNAL)
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativePushInbound(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    packet: JByteArray,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine_from_handle(handle) else {
            return FFI_ERR_NULL;
        };
        let packet = match env.convert_byte_array(&packet) {
            Ok(packet) => packet,
            Err(_) => return FFI_ERR_INVALID,
        };
        match engine.push_inbound(&packet) {
            Ok(()) => FFI_OK,
            Err(error) => ffi_error_code(&error),
        }
    }))
    .unwrap_or(FFI_ERR_INTERNAL)
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeDrainOutbound(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    buffer: JByteArray,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine_from_handle(handle) else {
            return FFI_ERR_NULL;
        };
        let capacity = match env.get_array_length(&buffer) {
            Ok(length) if length > 0 => usize::try_from(length).unwrap_or(0),
            _ => return FFI_ERR_BUFFER,
        };
        let mut packet = vec![0u8; capacity];
        match engine.drain_outbound(&mut packet) {
            Ok(Some(len)) => {
                let bytes: Vec<i8> = packet[..len].iter().map(|byte| *byte as i8).collect();
                match env.set_byte_array_region(&buffer, 0, &bytes) {
                    Ok(()) => jint::try_from(len).unwrap_or(FFI_ERR_BUFFER),
                    Err(_) => FFI_ERR_INTERNAL,
                }
            }
            Ok(None) => 0,
            Err(_) => FFI_ERR_BUFFER,
        }
    }))
    .unwrap_or(FFI_ERR_INTERNAL)
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeNextEvent(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine_from_handle(handle) else {
            return std::ptr::null_mut();
        };
        match engine.next_event() {
            Ok(Some(event)) => json_string(&mut env, &event),
            _ => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeSnapshot(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine_from_handle(handle) else {
            return std::ptr::null_mut();
        };
        json_string(&mut env, &engine.snapshot())
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeLastError(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine_from_handle(handle) else {
            return std::ptr::null_mut();
        };
        match engine.last_error() {
            Some(error) => json_string(&mut env, &error),
            None => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeRunSelfTest(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    family: jint,
    timeout_ms: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine_from_handle(handle) else {
            return std::ptr::null_mut();
        };
        let family = match family {
            4 => IpFamily::V4,
            6 => IpFamily::V6,
            _ => return std::ptr::null_mut(),
        };
        let timeout =
            std::time::Duration::from_millis(u64::try_from(timeout_ms).unwrap_or(0).max(100));
        match engine.run_selftest(family, timeout) {
            Ok(report) => json_string(&mut env, &report),
            Err(_) => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativePushNetworkChange(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    kind: jint,
    interface_count: jint,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine_from_handle(handle) else {
            return FFI_ERR_NULL;
        };
        let Some(kind) = NetworkChangeKind::from_code(kind as u32) else {
            return FFI_ERR_INVALID;
        };
        let count = usize::try_from(interface_count).unwrap_or(0);
        match engine.push_network_change(kind, count) {
            Ok(()) => FFI_OK,
            Err(error) => ffi_error_code(&error),
        }
    }))
    .unwrap_or(FFI_ERR_INTERNAL)
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeSetSocketProtector(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    protector: JObject,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(engine) = engine_from_handle(handle) else {
            return FFI_ERR_NULL;
        };
        if protector.is_null() {
            return FFI_ERR_INVALID;
        }
        let vm = match env.get_java_vm() {
            Ok(vm) => vm,
            Err(_) => return FFI_ERR_INTERNAL,
        };
        let object = match env.new_global_ref(protector) {
            Ok(object) => object,
            Err(_) => return FFI_ERR_INTERNAL,
        };
        engine.set_socket_protector(Arc::new(JniSocketProtector { vm, object }));
        FFI_OK
    }))
    .unwrap_or(FFI_ERR_INTERNAL)
}

#[no_mangle]
pub extern "system" fn Java_com_meshvia_core_MeshViaCore_nativeDestroy(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if handle == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the handle was allocated by nativeCreate and ownership is
        // transferred back exactly once.
        drop(unsafe { Box::from_raw((handle as usize) as *mut Engine) });
    }));
}

fn ffi_error_code(error: &MeshError) -> jint {
    match error.code {
        ErrorCode::Backpressure => meshvia_ffi::FFI_ERR_BACKPRESSURE,
        ErrorCode::NotRunning | ErrorCode::AlreadyRunning | ErrorCode::PermissionDenied => {
            meshvia_ffi::FFI_ERR_STATE
        }
        ErrorCode::PlatformClosed => meshvia_ffi::FFI_ERR_CLOSED,
        ErrorCode::InvalidConfiguration
        | ErrorCode::InvalidInstanceId
        | ErrorCode::InvalidNetworkId
        | ErrorCode::InvalidDeviceId
        | ErrorCode::InvalidLength
        | ErrorCode::PacketTooLong
        | ErrorCode::InvalidFrame => FFI_ERR_INVALID,
        _ => FFI_ERR_INTERNAL,
    }
}
