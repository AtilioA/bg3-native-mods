//! Parts of a mapped file.

/// The address of a part of a view, if it lies inside.
#[must_use]
pub fn part((start, size): (usize, usize), offset: usize, length: usize) -> Option<usize> {
    let end = offset.checked_add(length)?;
    (length != 0 && end <= size).then(|| start.checked_add(offset))?
}

#[cfg(kani)]
#[kani::proof]
fn a_part_lies_inside_the_view() {
    let (start, size, offset, length): (usize, usize, usize, usize) = kani::any();
    kani::assume(start.checked_add(size).is_some());
    let fits = length != 0 && offset as u128 + length as u128 <= size as u128;
    let found = part((start, size), offset, length);
    assert_eq!(found, fits.then(|| start + offset));
}
