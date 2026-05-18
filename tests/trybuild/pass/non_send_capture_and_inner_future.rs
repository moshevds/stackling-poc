use std::cell::RefCell;
use std::rc::Rc;

fn main() {
    let captured = Rc::new(RefCell::new(1));

    let _future = stackling_poc::run(move |executor| {
        let inner = Rc::clone(&captured);

        executor.block_on(async move {
            *inner.borrow_mut() += 1;
        });

        *captured.borrow()
    });
}
