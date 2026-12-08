//! The owners a list recreate may place its elements on.

/// Most owners a nearby recreate keeps: the ruined lists and the lists
/// nearest the removed elements.
pub(crate) const RECREATE_NEARBY_OWNERS: usize = 8;

/// The owners a list recreate trials, fixed when the ruin is emitted.
///
/// `All` trials every owner. `Nearby` trials only the listed owners,
/// ascending, and the first eligible empty owner when the ruin does not skip
/// empty destinations. A ruin emitted from a list with a cross-position
/// distance meter, no owner restriction, no precedence and no element groups
/// lists the lists it removes from and the lists nearest its removed
/// elements; every other ruin trials every owner. Owners are kept as `u16`
/// so a ruin move stays no larger than the largest list move; an owner past
/// `u16::MAX` makes the ruin trial every owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RecreateDestinations {
    owners: [u16; RECREATE_NEARBY_OWNERS],
    /// `0` trials every owner.
    len: u8,
}

impl RecreateDestinations {
    /// Every owner.
    pub(crate) const ALL: Self = Self {
        owners: [0; RECREATE_NEARBY_OWNERS],
        len: 0,
    };

    /// The listed owners, at most [`RECREATE_NEARBY_OWNERS`], in any order;
    /// they are kept ascending and distinct. No owner, or an owner past
    /// `u16::MAX`, means every owner.
    pub(crate) fn nearby(owners: impl IntoIterator<Item = usize>) -> Self {
        let mut destinations = Self::ALL;
        for owner in owners {
            let Ok(owner) = u16::try_from(owner) else {
                return Self::ALL;
            };
            let len = usize::from(destinations.len);
            if destinations.owners[..len].contains(&owner) {
                continue;
            }
            assert!(
                len < RECREATE_NEARBY_OWNERS,
                "nearby recreate keeps at most {RECREATE_NEARBY_OWNERS} owners"
            );
            destinations.owners[len] = owner;
            destinations.len += 1;
        }
        let len = usize::from(destinations.len);
        destinations.owners[..len].sort_unstable();
        destinations
    }

    /// The listed owners ascending, or `None` for every owner.
    pub(crate) fn owners(&self) -> Option<impl Iterator<Item = usize> + '_> {
        (self.len > 0).then(|| {
            self.owners[..usize::from(self.len)]
                .iter()
                .map(|&owner| usize::from(owner))
        })
    }
}
