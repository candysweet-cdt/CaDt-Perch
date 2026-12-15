//! 窗口绘制只消费已解析的语义和布局，不访问账号或平台协议。
pub(crate) mod dialog;
pub(crate) mod draw;
pub(crate) mod layout;
mod surface;
pub(crate) mod system;
pub(crate) mod text;
pub mod tokens;
mod view;
pub(crate) mod workbench;

#[cfg(test)]
mod native_test;
