//! 各平台适配器。平台和区服的启用范围以应用层注册表为准。

// 适配器接口在 UI 接入前先由只读探针与单元测试调用。
#![allow(dead_code)]

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod minimax;
pub mod qoder;
pub mod workbuddy;
pub mod zcode;
