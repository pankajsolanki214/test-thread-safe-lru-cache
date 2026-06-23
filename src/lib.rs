use std::collections::HashMap;
use std::sync::Mutex;

struct Node<K, V> {
    key: K,
    value: V,
    prev: Option<usize>,
    next: Option<usize>,
}

struct Inner<K, V> {
    capacity: usize,
    map: HashMap<K, usize>,         // key -> node index
    nodes: Vec<Option<Node<K, V>>>, // None = vacant slot
    free_list: Vec<usize>,
    head: Option<usize>, // LRU
    tail: Option<usize>, // MRU
    len: usize,
}

impl<K, V> Inner<K, V>
where
    K: Eq + std::hash::Hash + Clone,
{
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            map: HashMap::new(),
            nodes: Vec::new(),
            free_list: Vec::new(),
            head: None,
            tail: None,
            len: 0,
        }
    }

    // Reuse a vacated slot when possible; otherwise append.
    fn alloc_slot(&mut self) -> usize {
        if let Some(idx) = self.free_list.pop() {
            idx
        } else {
            let idx = self.nodes.len();
            self.nodes.push(None);
            idx
        }
    }

    // Remove idx from the list without freeing its slot.
    fn detach(&mut self, idx: usize) {
        // Read links first so we can mutate other nodes below.
        let (prev, next) = {
            let node = self.nodes[idx].as_ref().expect("node must exist");
            (node.prev, node.next)
        };

        match prev {
            Some(p) => self.nodes[p].as_mut().unwrap().next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.nodes[n].as_mut().unwrap().prev = prev,
            None => self.tail = prev,
        }

        let node = self.nodes[idx].as_mut().unwrap();
        node.prev = None;
        node.next = None;
    }

    fn push_tail(&mut self, idx: usize) {
        let old_tail = self.tail;

        // Drop the borrow on nodes[idx] before touching nodes[old_tail].
        {
            let node = self.nodes[idx].as_mut().unwrap();
            node.prev = old_tail;
            node.next = None;
        }

        if let Some(t) = old_tail {
            self.nodes[t].as_mut().unwrap().next = Some(idx);
        } else {
            self.head = Some(idx);
        }

        self.tail = Some(idx);
    }

    fn move_to_tail(&mut self, idx: usize) {
        if self.tail == Some(idx) {
            return;
        }
        self.detach(idx);
        self.push_tail(idx);
    }

    fn evict_lru(&mut self) {
        let idx = self.head.expect("evict called on empty cache");
        let node = self.nodes[idx].take().expect("head node must exist");
        let key = node.key;

        self.head = node.next;
        if let Some(n) = node.next {
            self.nodes[n].as_mut().unwrap().prev = None;
        } else {
            self.tail = None;
        }

        self.map.remove(&key);
        // slot can be reused on next insert
        self.free_list.push(idx);
        self.len -= 1;
    }

    fn get(&mut self, key: &K) -> Option<V>
    where
        V: Clone,
    {
        let idx = *self.map.get(key)?;
        let value = self.nodes[idx].as_ref().unwrap().value.clone();
        self.move_to_tail(idx);
        Some(value)
    }

    fn put(&mut self, key: K, value: V) {
        if self.capacity == 0 {
            return;
        }

        if let Some(&idx) = self.map.get(&key) {
            self.nodes[idx].as_mut().unwrap().value = value;
            self.move_to_tail(idx);
            return;
        }

        if self.len >= self.capacity {
            // frees one slot via free_list
            self.evict_lru();
        }

        let idx = self.alloc_slot();
        self.nodes[idx] = Some(Node {
            key: key.clone(),
            value,
            prev: None,
            next: None,
        });
        self.map.insert(key, idx);
        self.push_tail(idx);
        self.len += 1;
    }
}

pub struct ThreadSafeLruCache<K, V> {
    // One mutex: get also updates recency, so it needs exclusive access.
    inner: Mutex<Inner<K, V>>,
}

impl<K, V> ThreadSafeLruCache<K, V>
where
    K: Eq + std::hash::Hash + Clone,
{
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(Inner::new(capacity)),
        }
    }

    pub fn put(&self, key: K, value: V) {
        self.inner.lock().unwrap().put(key, value);
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().len
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<K, V> ThreadSafeLruCache<K, V>
where
    K: Eq + std::hash::Hash + Clone,
    V: Clone,
{
    pub fn get(&self, key: &K) -> Option<V> {
        self.inner.lock().unwrap().get(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn empty_cache() {
        let cache = ThreadSafeLruCache::<i32, i32>::new(2);
        assert!(cache.is_empty());
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.get(&1), None);
    }

    #[test]
    fn insert_and_get() {
        let cache = ThreadSafeLruCache::new(2);
        cache.put(1, "a");
        cache.put(2, "b");

        assert_eq!(cache.get(&1), Some("a"));
        assert_eq!(cache.get(&2), Some("b"));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn update_existing_key() {
        let cache = ThreadSafeLruCache::new(2);
        cache.put(1, "a");
        cache.put(2, "b");
        cache.put(1, "updated");

        assert_eq!(cache.get(&1), Some("updated"));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn evicts_oldest_entry() {
        let cache = ThreadSafeLruCache::new(2);
        cache.put(1, "a");
        cache.put(2, "b");
        cache.put(3, "c");

        assert_eq!(cache.get(&1), None);
        assert_eq!(cache.get(&2), Some("b"));
        assert_eq!(cache.get(&3), Some("c"));
    }

    #[test]
    fn get_refreshes_entry() {
        let cache = ThreadSafeLruCache::new(2);
        cache.put(1, "a");
        cache.put(2, "b");
        cache.get(&1);
        cache.put(3, "c");

        assert_eq!(cache.get(&1), Some("a"));
        assert_eq!(cache.get(&2), None);
        assert_eq!(cache.get(&3), Some("c"));
    }

    #[test]
    fn updating_existing_entry_refreshes_it() {
        let cache = ThreadSafeLruCache::new(2);

        cache.put(1, "a");
        cache.put(2, "b");
        cache.put(1, "updated");
        cache.put(3, "c");

        assert_eq!(cache.get(&1), Some("updated"));
        assert_eq!(cache.get(&2), None);
        assert_eq!(cache.get(&3), Some("c"));
    }

    #[test]
    fn zero_capacity_never_stores_values() {
        let cache = ThreadSafeLruCache::new(0);
        cache.put(1, "a");

        assert!(cache.is_empty());
        assert_eq!(cache.get(&1), None);
    }

    #[test]
    fn capacity_one() {
        let cache = ThreadSafeLruCache::new(1);
        cache.put(1, "a");
        assert_eq!(cache.get(&1), Some("a"));

        cache.put(2, "b");
        assert_eq!(cache.get(&1), None);
        assert_eq!(cache.get(&2), Some("b"));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn len_and_is_empty_should_work() {
        let cache = ThreadSafeLruCache::new(3);
        assert!(cache.is_empty());

        cache.put(1, 10);
        assert!(!cache.is_empty());
        assert_eq!(cache.len(), 1);

        cache.put(2, 20);
        cache.put(3, 30);
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn repeated_evictions_reuse_slots() {
        let cache = ThreadSafeLruCache::new(2);
        for i in 1..=100 {
            cache.put(i, i);
        }

        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(&98), None);
        assert_eq!(cache.get(&99), Some(99));
        assert_eq!(cache.get(&100), Some(100));
    }

    #[test]
    fn update_at_full_capacity_does_not_evict() {
        let cache = ThreadSafeLruCache::new(2);
        cache.put(1, "a");
        cache.put(2, "b");
        cache.put(1, "updated");

        assert_eq!(cache.len(), 2);

        // After refresh, order is LRU=2, MRU=1. Next insert should evict 2, not 1.
        cache.put(3, "c");

        assert_eq!(cache.get(&1), Some("updated"));
        assert_eq!(cache.get(&2), None);
        assert_eq!(cache.get(&3), Some("c"));
    }

    #[test]
    fn sequential_lru_simulation() {
        let cache = ThreadSafeLruCache::new(3);

        cache.put("a", 1);
        cache.put("b", 2);
        cache.put("c", 3);
        assert_eq!(cache.len(), 3);

        assert_eq!(cache.get(&"a"), Some(1));
        cache.put("d", 4);
        assert_eq!(cache.get(&"b"), None);
        assert_eq!(cache.get(&"a"), Some(1));
        assert_eq!(cache.get(&"c"), Some(3));
        assert_eq!(cache.get(&"d"), Some(4));

        cache.put("c", 30);
        cache.put("e", 5);
        assert_eq!(cache.get(&"a"), None);
        assert_eq!(cache.get(&"d"), Some(4));
        assert_eq!(cache.get(&"c"), Some(30));
        assert_eq!(cache.get(&"e"), Some(5));
    }

    #[test]
    fn get_missing_key_leaves_cache_unchanged() {
        let cache = ThreadSafeLruCache::new(2);
        cache.put(1, 10);

        assert_eq!(cache.get(&2), None);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&1), Some(10));
    }

    #[test]
    fn get_on_mru_does_not_break_order() {
        let cache = ThreadSafeLruCache::new(2);
        cache.put(1, "a");
        cache.put(2, "b");

        assert_eq!(cache.get(&2), Some("b"));
        cache.put(3, "c");

        assert_eq!(cache.get(&1), None);
        assert_eq!(cache.get(&2), Some("b"));
        assert_eq!(cache.get(&3), Some("c"));
    }

    #[test]
    fn concurrent_mixed_access_should_work() {
        let cache = Arc::new(ThreadSafeLruCache::new(50));
        let mut handles = vec![];

        for t in 0..8 {
            let cache = Arc::clone(&cache);
            handles.push(thread::spawn(move || {
                for i in 0..500 {
                    let key = (t * 500 + i) % 100;
                    if i % 3 == 0 {
                        cache.put(key, i);
                    } else {
                        let _ = cache.get(&key);
                    }
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        assert!(cache.len() <= 50);
    }

    #[test]
    fn concurrent_eviction_stress_should_work() {
        let cache = Arc::new(ThreadSafeLruCache::new(10));
        let mut handles = vec![];

        for start in 0..4 {
            let cache = Arc::clone(&cache);
            handles.push(thread::spawn(move || {
                for i in 0..200 {
                    let key = start * 200 + i;
                    cache.put(key, key);
                    if key > 0 {
                        let _ = cache.get(&(key - 1));
                    }
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        assert!(cache.len() <= 10);
        assert!(!cache.is_empty());
    }
}
