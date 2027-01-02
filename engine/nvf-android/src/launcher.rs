//! Thin JNI boundary; this activity never calls the Bevy game entry point.
use jni::{objects::{JClass, JString}, sys::jstring, JNIEnv};

#[no_mangle]
pub extern "system" fn Java_org_nvforever_android_MobileLauncher_request(
    mut env: JNIEnv<'_>,
    class: JClass<'_>,
    home: JString<'_>,
    request: JString<'_>,
) -> jstring {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> jni::errors::Result<jstring> {
        let home: String = env.get_string(&home)?.into();
        let request: String = env.get_string(&request)?.into();
        let response = nvf_launcher::mobile::request(home.as_ref(), &request, |url| {
            let frame_result = env.with_local_frame(8, |env| -> jni::errors::Result<Option<String>> {
                let address = env.new_string(url)?;
                let text = env.call_static_method(&class, "getHttps", "(Ljava/lang/String;)Ljava/lang/String;", &[(&address).into()])?.l()?;
                if text.is_null() {
                    return Ok(None);
                }
                let text: JString<'_> = text.into();
                let body: String = env.get_string(&text)?.into();
                Ok(Some(body))
            });
            let body = match frame_result {
                Ok(body) => body,
                Err(e) => {
                    if env.exception_check().unwrap_or(false) {
                        let _ = env.exception_clear();
                    }
                    return Err(e.to_string());
                }
            };
            body.ok_or_else(|| format!("Could not read {url}"))
        });
        Ok(env.new_string(response)?.into_raw())
    }));
    match outcome {
        Ok(Ok(text)) => text,
        Ok(Err(_)) => {
            if !env.exception_check().unwrap_or(false) {
                let _ = env.throw_new("java/io/IOException", "Android launcher backend could not read its request");
            }
            std::ptr::null_mut()
        }
        Err(_) => {
            if !env.exception_check().unwrap_or(false) {
                let _ = env.throw_new("java/io/IOException", "Android launcher backend encountered an internal error");
            }
            std::ptr::null_mut()
        }
    }
}
