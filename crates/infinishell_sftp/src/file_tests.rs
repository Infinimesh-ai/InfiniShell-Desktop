use super::open_flags;
use crate::types::OpenOptions;
use ssh2::OpenFlags;

#[test]
fn exclusive_creation_sets_the_wire_flag_without_truncating() {
    assert_eq!(
        open_flags(&OpenOptions::create_new()),
        OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUSIVE
    );
    assert_eq!(
        open_flags(&OpenOptions::write()),
        OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::TRUNCATE
    );
    assert_eq!(
        open_flags(&OpenOptions::append()),
        OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::APPEND
    );
}
