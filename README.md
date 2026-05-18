# Stacklings

Stacklings are stackful execution contexts wrapped in a `Future`. They let 
blocking-style Rust code run inside async programs by replacing only the I/O
boundary with async-aware adapters.

They were created to simplify writing isolated tests for code that is
intentionally structured as blocking I/O. But the concept is very general and is
well-suited for many other use-cases. Together with the async executor of your
choice, stacklings can be used as greenthreads / fibers / stackful coroutines.

The current code must be seen as a proof of concept. A feature like this has
been on my wishlist for a number of years, and now I let an LLM implement it.

If there is enough interest in this - from me or other people - then perhaps it
can become more than a proof of concept. But right now, it is not.
