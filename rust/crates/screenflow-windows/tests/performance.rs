//! O modo de desempenho contado por pedido, sem o Windows.

use screenflow_windows::performance::{Performance, PerformanceSystem};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Fake(Arc<Mutex<Vec<&'static str>>>);

impl PerformanceSystem for Fake {
    fn apply(&self) {
        self.0.lock().unwrap().push("liga");
    }
    fn restore(&self) {
        self.0.lock().unwrap().push("desliga");
    }
}

#[test]
fn turns_on_with_the_first_request_and_off_with_the_last() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let performance = Performance::new(Fake(calls.clone()));
    let host = performance.request();
    let viewer = performance.request();
    assert_eq!(performance.users(), 2);
    assert_eq!(*calls.lock().unwrap(), ["liga"]);
    drop(host);
    assert_eq!(*calls.lock().unwrap(), ["liga"]);
    drop(viewer);
    assert_eq!(*calls.lock().unwrap(), ["liga", "desliga"]);
    let again = performance.request();
    drop(again);
    assert_eq!(*calls.lock().unwrap(), ["liga", "desliga", "liga", "desliga"]);
    assert_eq!(performance.users(), 0);
}
