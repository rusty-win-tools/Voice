#[path = r"..\..\..\src\files.rs"]
pub mod files;
#[path = r"..\..\..\src\speech.rs"]
pub mod speech;
pub mod store;

pub mod transcript {
    use crate::store as pulse_ui;
    include!(r"..\..\..\src\transcript.rs");
}
