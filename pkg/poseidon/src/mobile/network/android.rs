//! Android network-change entry point.

use jni::{EnvUnowned, objects::JClass};

#[unsafe(no_mangle)]
extern "system" fn Java_me_yach_mobile_YachActivity_networkChanged(_: EnvUnowned<'_>, _: JClass<'_>) {
    super::notify();
}
