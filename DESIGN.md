# Design

## Data structures

- `HashMap<K, usize>` — key to node index
- `Vec<Option<Node<K, V>>>` — node storage; `None` means a vacant slot
- `free_list` — reused indices after eviction (keeps map indices stable)
- `head` / `tail` — LRU and MRU ends of a doubly-linked list

## Synchronization

One `std::sync::Mutex` wraps all inner state. `get` updates recency, so it needs the same exclusive access as `put`. A `RwLock` would not help without relaxing LRU semantics.

## LRU under concurrency

List updates happen only while the mutex is held. Eviction removes `head` and returns the slot to `free_list`. `get` and `put` on an existing key move that node to the tail.

Average time for `get` and `put` is O(1).

## Trade-offs

- **Single mutex** — simple and correct, but serializes all access.
- **Clone on get** — easy API; large values may pay extra cloning cost.
- **Vec + free list** — more code than using a crate, but bounded memory and stable indices.

## Known limitations

- Mutex poisoning: `lock().unwrap()` panics if a thread panicked while holding the lock. Acceptable here; production code might handle poison explicitly.
- Internal `unwrap()` / `expect()` calls rely on private invariants. They should only panic if the cache implementation itself is wrong.
- No async API; eviction is fixed LRU.
- High contention means threads wait on the lock.

## Running tests

```bash
cargo test
cargo fmt
cargo clippy -- -D warnings
```
