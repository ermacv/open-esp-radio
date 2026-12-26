extern crate std;

use super::*;

/// A component that keeps the path it is issued at.
struct Named;

/// What [`Named`] issues at `Path`.
struct Part<Path>(core::marker::PhantomData<fn() -> Path>);

impl PoolSet for Named {
    type Pools<'id, Path: PoolPath> = Part<Path>;
    type End<'id> = ();

    fn build<'id, Path: PoolPath>(_builder: PoolBuilder<'id, Path>) -> Self::Pools<'id, Path> {
        Part(core::marker::PhantomData)
    }
}

/// The path a part was issued at.
fn path_of<Path>(_part: &Part<Path>) -> &'static str {
    core::any::type_name::<Path>()
}

#[test]
fn each_component_of_a_layout_is_issued_at_its_own_path() {
    let (first, (nested, second), ()) = Mint::<(Named, (Named, Named), ())>::new().into_pools();
    let paths = [path_of(&first), path_of(&nested), path_of(&second)];
    assert_ne!(paths[0], paths[1]);
    assert_ne!(paths[1], paths[2]);
    assert_ne!(paths[0], paths[2]);
}

#[test]
fn a_layouts_issuance_occupies_no_storage() {
    type Layout = (Named, (Named,));
    assert_eq!(core::mem::size_of::<Mint<'_, Layout>>(), 0);
    assert_eq!(core::mem::size_of::<PoolBuilder<'_>>(), 0);
    assert_eq!(core::mem::size_of::<Pools<'_, Layout>>(), 0);
    let () = Mint::<()>::new().into_pools();
}
