use std::sync::Mutex;

pub fn for_each<T: Send>(
    items: impl ExactSizeIterator<Item = T> + Send,
    jobs: usize,
    work: impl Fn(T) + Sync,
) {
    for_each_while(items, jobs, || true, work);
}

/// Stops taking new items when the predicate becomes false. In-flight work finishes.
pub fn for_each_while<T: Send>(
    items: impl ExactSizeIterator<Item = T> + Send,
    jobs: usize,
    keep_going: impl Fn() -> bool + Sync,
    work: impl Fn(T) + Sync,
) {
    let workers = jobs.max(1).min(items.len());
    let queue = Mutex::new(items);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while keep_going() {
                    let Some(item) = queue.lock().unwrap().next() else {
                        break;
                    };
                    work(item);
                }
            });
        }
    });
}

/// Runs ready tasks as soon as their prerequisites complete. The boolean
/// reports whether every task completed successfully.
pub fn for_each_ready<T: Send>(
    tasks: Vec<(T, Vec<usize>)>,
    jobs: usize,
    work: impl Fn(T) -> bool + Sync,
) -> bool {
    use std::collections::VecDeque;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::sync::Condvar;

    struct Queue<T> {
        tasks: Vec<Option<T>>,
        pending: Vec<usize>,
        ready: VecDeque<usize>,
        active: usize,
        remaining: usize,
        stopped: bool,
    }

    let total = tasks.len();
    let mut dependents = vec![vec![]; total];
    let mut pending = Vec::with_capacity(total);
    let mut ready = VecDeque::new();
    let tasks = tasks
        .into_iter()
        .enumerate()
        .map(|(index, (task, prerequisites))| {
            if prerequisites.is_empty() {
                ready.push_back(index);
            }
            pending.push(prerequisites.len());
            for prerequisite in prerequisites {
                dependents[prerequisite].push(index);
            }
            Some(task)
        })
        .collect();
    let queue = Mutex::new(Queue {
        tasks,
        pending,
        ready,
        active: 0,
        remaining: total,
        stopped: false,
    });
    let wake = Condvar::new();
    std::thread::scope(|scope| {
        for _ in 0..jobs.max(1).min(total) {
            scope.spawn(|| {
                loop {
                    let (index, task) = {
                        let mut state = queue.lock().unwrap();
                        loop {
                            if state.stopped {
                                return;
                            }
                            if let Some(index) = state.ready.pop_front() {
                                state.active += 1;
                                break (index, state.tasks[index].take().unwrap());
                            }
                            if state.active == 0 {
                                return;
                            }
                            state = wake.wait(state).unwrap();
                        }
                    };
                    let result = catch_unwind(AssertUnwindSafe(|| work(task)));
                    {
                        let mut state = queue.lock().unwrap();
                        state.active -= 1;
                        if matches!(result, Ok(true)) {
                            state.remaining -= 1;
                            for &next in &dependents[index] {
                                state.pending[next] -= 1;
                                if state.pending[next] == 0 {
                                    state.ready.push_back(next);
                                }
                            }
                        } else {
                            state.stopped = true;
                        }
                        wake.notify_all();
                    }
                    if let Err(panic) = result {
                        resume_unwind(panic);
                    }
                }
            });
        }
    });
    queue.into_inner().unwrap().remaining == 0
}
