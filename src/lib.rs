#[doc(hidden)]
pub mod app_logic;
pub mod criteria;
pub mod excel;
pub mod file_format;
#[doc(hidden)]
pub mod folder_check;
mod hits;
pub mod matcher;
pub mod odf;
pub mod office_opener;
mod opc;
pub mod parser_registry;
pub mod pdf;
pub mod powerpoint;
pub mod result;
pub mod search_controller;
pub mod searcher;
pub mod session;
pub mod shell_open;
#[cfg(all(test, windows))]
mod test_links;
pub mod text;
pub mod word;
mod xml_ns;
pub mod xml_util;
pub mod zip_util;
