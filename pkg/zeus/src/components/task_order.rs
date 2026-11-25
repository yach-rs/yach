//! The two orders every task list offers: the order the work can happen in, or by title.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};

use hades::tasks::{StageTask, StageTasks};

/// How a task list is ordered.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum TaskOrder {
    /// A task always follows the tasks it waits on; ties go by title.
    #[default]
    Dependencies,
    /// By title, numbers compared as numbers, so `2` comes before `10`.
    Title,
}

/// The stage's tasks in the chosen order.
pub(crate) fn ordered(stage: &StageTasks, order: TaskOrder) -> Vec<&StageTask> {
    let mut by_title: Vec<&StageTask> = stage.tasks.iter().collect();
    by_title.sort_by(|a, b| title_order(&a.title, &b.title));
    if order == TaskOrder::Title {
        return by_title;
    }
    // Kahn's algorithm over title rank, so ready tasks come out in title order.
    let rank: HashMap<_, _> = by_title
        .iter()
        .enumerate()
        .map(|(rank, task)| (task.id, rank))
        .collect();
    let mut waiting = vec![0usize; by_title.len()];
    let mut unblocks: Vec<Vec<usize>> = vec![Vec::new(); by_title.len()];
    for edge in &stage.dependencies {
        if let (Some(&task), Some(&dependency)) = (rank.get(&edge.task_id), rank.get(&edge.depends_on))
            && task != dependency
        {
            waiting[task] += 1;
            unblocks[dependency].push(task);
        }
    }
    let mut ready: BTreeSet<usize> = (0..by_title.len())
        .filter(|&task| waiting[task] == 0)
        .collect();
    let mut placed = vec![false; by_title.len()];
    let mut result = Vec::with_capacity(by_title.len());
    while let Some(task) = ready.pop_first() {
        placed[task] = true;
        result.push(by_title[task]);
        for &next in &unblocks[task] {
            waiting[next] -= 1;
            if waiting[next] == 0 {
                ready.insert(next);
            }
        }
    }
    // Tasks caught in a cycle keep their title order at the end.
    result.extend(
        (0..by_title.len())
            .filter(|&task| !placed[task])
            .map(|task| by_title[task]),
    );
    result
}

/// Compares titles with runs of digits read as numbers, ignoring case.
fn title_order(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut digits = String::new();
                    while let Some(digit) = chars.next_if(char::is_ascii_digit) {
                        digits.push(digit);
                    }
                    digits.trim_start_matches('0').to_owned()
                };
                let (x, y) = (number(&mut a), number(&mut b));
                let ordering = x.len().cmp(&y.len()).then_with(|| x.cmp(&y));
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
            (Some(x), Some(y)) => {
                let ordering = x.to_lowercase().cmp(y.to_lowercase());
                if ordering != Ordering::Equal {
                    return ordering;
                }
                a.next();
                b.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use super::title_order;

    #[test]
    fn numbers_compare_as_numbers() {
        assert_eq!(title_order("02 Kea", "10 Kea"), Ordering::Less);
        assert_eq!(title_order("26 Zeus", "3 Kea"), Ordering::Greater);
        assert_eq!(title_order("01 a", "01 B"), Ordering::Less);
    }
}
