use solverforge_core::domain::PlanningSolution;

const END: usize = usize::MAX;

/// One construction pass only. Each insertion increments one length by one,
/// so the minimum bucket can never advance by more than one. Bucket heads
/// cover every possible length including the full declared list.
pub(super) struct Owners {
    pub(super) slot: usize,
    declared: bool,
    first: Option<usize>,
    active: Option<usize>,
    pub(super) limit: Option<usize>,
    heads: Vec<usize>,
    links: Vec<[usize; 2]>,
    min: usize,
}

impl Owners {
    pub(super) fn bind<S: PlanningSolution>(
        solution: &S,
        slot: usize,
        descriptor: usize,
        count: usize,
        source_count: usize,
    ) -> Self {
        let declared = solution
            .generated_first_fit_capacity(descriptor, 0)
            .is_some();
        let mut owners = Self {
            slot,
            declared,
            first: None,
            active: None,
            limit: None,
            heads: vec![END; source_count + 1],
            links: vec![[END; 2]; count],
            min: END,
        };
        for owner in (0..count).rev() {
            if S::HAS_PINNED_ENTITIES && solution.is_entity_pinned(descriptor, owner) {
                continue;
            }
            let len = solution
                .generated_list(descriptor, owner)
                .expect("generated list")
                .len();
            owners.first = Some(owner);
            let key = owners.key(solution, descriptor, owner, len);
            owners.insert(owner, key);
            owners.min = owners.min.min(key);
        }
        owners.active = owners.first;
        owners
    }

    fn key<S: PlanningSolution>(
        &self,
        solution: &S,
        descriptor: usize,
        owner: usize,
        len: usize,
    ) -> usize {
        if self.declared {
            usize::from(
                len >= solution
                    .generated_first_fit_capacity(descriptor, owner)
                    .expect("declared limit"),
            )
        } else {
            len
        }
    }

    fn insert(&mut self, owner: usize, key: usize) {
        let old = self.heads[key];
        if old != END {
            self.links[old][0] = owner;
        }
        self.links[owner] = [END, old];
        self.heads[key] = owner;
    }

    pub(super) fn preferred(&self) -> Option<usize> {
        let light = *self.heads.get(self.min)?;
        if self.declared {
            return if self.min == 0 {
                Some(light)
            } else {
                self.first
            };
        }
        self.active.or(Some(light))
    }

    pub(super) fn alternate(&self, owner: usize) -> Option<usize> {
        if self.declared {
            return None;
        }
        let light = *self.heads.get(self.min)?;
        if light != owner {
            return Some(light);
        }
        let next = self.links[owner][1];
        if next != END {
            return Some(next);
        }
        self.first.filter(|&o| o != owner)
    }

    pub(super) fn placed<S: PlanningSolution>(
        &mut self,
        solution: &S,
        descriptor: usize,
        owner: usize,
        free: bool,
    ) {
        let len = solution
            .generated_list(descriptor, owner)
            .expect("inserted list")
            .len();
        let before = self.key(solution, descriptor, owner, len - 1);
        let after = self.key(solution, descriptor, owner, len);
        if before != after {
            let [prev, next] = self.links[owner];
            if prev == END {
                self.heads[before] = next;
            } else {
                self.links[prev][1] = next;
            }
            if next != END {
                self.links[next][0] = prev;
            }
            self.insert(owner, after);
            if self.heads[self.min] == END {
                self.min += 1;
            }
        }
        if free && self.limit.is_some() {
            self.active = Some(owner);
        }
        if self.active == Some(owner) && self.limit.is_some_and(|limit| len >= limit) {
            self.active = None;
        }
    }
}
