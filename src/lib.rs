//! Overlay library: frame data collection and hardware readouts, shared by the overlay programs.

pub mod design;
pub mod amd;
pub mod collector;
pub mod collector_loop;
pub mod capture;
pub mod config;
pub mod frame_test;
pub mod fonts;
pub mod gpu;
pub mod hw;
pub mod icon;
pub mod intel;
pub mod logs;
pub mod process;
pub mod quit;
pub mod update;
pub mod vendors;
pub mod vrr;
pub mod settings_ui;
pub mod shown;
pub mod slides;
pub mod status;
pub mod theme;
#[cfg(debug_assertions)]
pub mod frame_log;
pub mod thread_cpu;
pub mod thread_load;
pub mod themes_data;
