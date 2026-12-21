use std::path::PathBuf;
use std::ptr;

use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;

use crate::runtime::{
    current_auth_url, mint_auth_url, start_embedded_daemon, stop_embedded_daemon,
};

const RUNTIME_EXCEPTION: &str = "java/lang/RuntimeException";

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn Java_org_mewser_android_NativeBridge_startDaemon<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    bind_addr: JString<'local>,
    config_path: JString<'local>,
    masterdns_path: JString<'local>,
) -> jstring {
    let bind = match read_required_string(&mut env, &bind_addr, "bind_addr") {
        Ok(s) => s,
        Err(msg) => return throw_and_null(&mut env, &msg),
    };
    let config = match read_required_string(&mut env, &config_path, "config_path") {
        Ok(s) => PathBuf::from(s),
        Err(msg) => return throw_and_null(&mut env, &msg),
    };
    let masterdns = match read_optional_string(&mut env, &masterdns_path) {
        Ok(opt) => opt.map(PathBuf::from),
        Err(msg) => return throw_and_null(&mut env, &msg),
    };

    match start_embedded_daemon(&bind, config, masterdns) {
        Ok(url) => new_jstring(&mut env, &url),
        Err(msg) => throw_and_null(&mut env, &msg),
    }
}

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn Java_org_mewser_android_NativeBridge_stopDaemon<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) {
    if let Err(msg) = stop_embedded_daemon() {
        let _ = env.throw_new(RUNTIME_EXCEPTION, msg);
    }
}

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn Java_org_mewser_android_NativeBridge_getAuthUrl<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    match current_auth_url() {
        Some(url) => new_jstring(&mut env, &url),
        None => ptr::null_mut(),
    }
}

#[no_mangle]
#[allow(non_snake_case)]
pub extern "system" fn Java_org_mewser_android_NativeBridge_mintAuthUrl<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    match mint_auth_url() {
        Some(url) => new_jstring(&mut env, &url),
        None => ptr::null_mut(),
    }
}

fn read_required_string(
    env: &mut JNIEnv<'_>,
    value: &JString<'_>,
    name: &str,
) -> Result<String, String> {
    if value.is_null() {
        return Err(format!("{name} must not be null"));
    }
    env.get_string(value)
        .map(Into::into)
        .map_err(|e| format!("failed to read {name}: {e}"))
}

fn read_optional_string(
    env: &mut JNIEnv<'_>,
    value: &JString<'_>,
) -> Result<Option<String>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let s: String = env
        .get_string(value)
        .map(Into::into)
        .map_err(|e| format!("failed to read optional string: {e}"))?;
    let trimmed = s.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

fn new_jstring(env: &mut JNIEnv<'_>, value: &str) -> jstring {
    match env.new_string(value) {
        Ok(jstr) => jstr.into_raw(),
        Err(e) => throw_and_null(env, &format!("failed to allocate JNI string: {e}")),
    }
}

fn throw_and_null(env: &mut JNIEnv<'_>, message: &str) -> jstring {
    let _ = env.throw_new(RUNTIME_EXCEPTION, message);
    ptr::null_mut()
}
