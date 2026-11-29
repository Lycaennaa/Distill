use std::io;

const POSIX_ACL_VERSION: u32 = 2;
const POSIX_ACL_USER_OBJ: u16 = 0x01;
const POSIX_ACL_USER: u16 = 0x02;
const POSIX_ACL_GROUP_OBJ: u16 = 0x04;
const POSIX_ACL_GROUP: u16 = 0x08;
const POSIX_ACL_MASK: u16 = 0x10;
const POSIX_ACL_OTHER: u16 = 0x20;

#[derive(Default)]
struct PosixAcl {
    owner: Option<u16>,
    users: Vec<(u32, u16)>,
    group_object: Option<u16>,
    groups: Vec<(u32, u16)>,
    mask: Option<u16>,
    other: Option<u16>,
}

fn invalid_posix_acl() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "malformed POSIX ACL")
}

fn parse_posix_acl(value: &[u8]) -> io::Result<PosixAcl> {
    let version_bytes = value.get(..4).ok_or_else(invalid_posix_acl)?;
    let version =
        u32::from_le_bytes(<[u8; 4]>::try_from(version_bytes).map_err(|_| invalid_posix_acl())?);
    if version != POSIX_ACL_VERSION {
        return Err(invalid_posix_acl());
    }

    let entries = value.get(4..).ok_or_else(invalid_posix_acl)?;
    let (chunks, remainder) = entries.as_chunks::<8>();
    let mut acl = PosixAcl::default();
    let mut last_order = None;
    for entry in chunks {
        let [
            tag_low,
            tag_high,
            permissions_low,
            permissions_high,
            id_0,
            id_1,
            id_2,
            id_3,
        ] = *entry;
        let tag = u16::from_le_bytes([tag_low, tag_high]);
        let permissions = u16::from_le_bytes([permissions_low, permissions_high]);
        let id = u32::from_le_bytes([id_0, id_1, id_2, id_3]);
        if permissions & !0x07 != 0 {
            return Err(invalid_posix_acl());
        }

        let order = match tag {
            POSIX_ACL_USER_OBJ => 0,
            POSIX_ACL_USER => 1,
            POSIX_ACL_GROUP_OBJ => 2,
            POSIX_ACL_GROUP => 3,
            POSIX_ACL_MASK => 4,
            POSIX_ACL_OTHER => 5,
            _ => return Err(invalid_posix_acl()),
        };
        if last_order.is_some_and(|previous| order < previous) {
            return Err(invalid_posix_acl());
        }
        last_order = Some(order);

        let undefined_id = u32::MAX;
        match tag {
            POSIX_ACL_USER_OBJ => {
                if id != undefined_id || acl.owner.replace(permissions).is_some() {
                    return Err(invalid_posix_acl());
                }
            }
            POSIX_ACL_USER => {
                if id == undefined_id
                    || acl
                        .users
                        .last()
                        .is_some_and(|(previous_id, _)| id <= *previous_id)
                {
                    return Err(invalid_posix_acl());
                }
                acl.users.push((id, permissions));
            }
            POSIX_ACL_GROUP_OBJ => {
                if id != undefined_id || acl.group_object.replace(permissions).is_some() {
                    return Err(invalid_posix_acl());
                }
            }
            POSIX_ACL_GROUP => {
                if id == undefined_id
                    || acl
                        .groups
                        .last()
                        .is_some_and(|(previous_id, _)| id <= *previous_id)
                {
                    return Err(invalid_posix_acl());
                }
                acl.groups.push((id, permissions));
            }
            POSIX_ACL_MASK => {
                if id != undefined_id || acl.mask.replace(permissions).is_some() {
                    return Err(invalid_posix_acl());
                }
            }
            POSIX_ACL_OTHER => {
                if id != undefined_id || acl.other.replace(permissions).is_some() {
                    return Err(invalid_posix_acl());
                }
            }
            _ => return Err(invalid_posix_acl()),
        }
    }

    if !remainder.is_empty()
        || acl.owner.is_none()
        || acl.group_object.is_none()
        || acl.other.is_none()
        || ((!acl.users.is_empty() || !acl.groups.is_empty()) && acl.mask.is_none())
    {
        return Err(invalid_posix_acl());
    }
    Ok(acl)
}

fn posix_acl_has_untrusted_access(
    value: &[u8],
    current_uid: u32,
    is_directory: bool,
) -> io::Result<bool> {
    let acl = parse_posix_acl(value)?;
    let mask = acl.mask.unwrap_or(0x07);
    let sensitive_permissions = if is_directory { 0x02 } else { 0x07 };

    if acl.users.iter().any(|(uid, permissions)| {
        *uid != current_uid && *uid != 0 && permissions & mask & sensitive_permissions != 0
    }) || acl
        .groups
        .iter()
        .any(|(_, permissions)| permissions & mask & sensitive_permissions != 0)
        || acl
            .group_object
            .is_some_and(|permissions| permissions & mask & sensitive_permissions != 0)
        || acl
            .other
            .is_some_and(|permissions| permissions & sensitive_permissions != 0)
    {
        return Ok(true);
    }
    Ok(false)
}
pub(super) fn linux_acl_has_disallowed_access(
    access_acl: Option<&[u8]>,
    default_acl: Option<&[u8]>,
    current_uid: u32,
    is_directory: bool,
) -> io::Result<bool> {
    if let Some(access_acl) = access_acl
        && posix_acl_has_untrusted_access(access_acl, current_uid, is_directory)?
    {
        return Ok(true);
    }
    if is_directory && let Some(default_acl) = default_acl {
        // Default entries are constrained by the requested mode on child creation.
        // Distill checks each child's resulting access ACL before use.
        parse_posix_acl(default_acl)?;
    }
    Ok(false)
}

#[cfg(test)]
mod posix_acl_tests {
    use super::{
        POSIX_ACL_GROUP, POSIX_ACL_GROUP_OBJ, POSIX_ACL_MASK, POSIX_ACL_OTHER, POSIX_ACL_USER,
        POSIX_ACL_USER_OBJ, linux_acl_has_disallowed_access, parse_posix_acl,
    };

    fn acl(entries: &[(u16, u16, u32)]) -> Vec<u8> {
        let mut value = Vec::new();
        value.extend_from_slice(&2_u32.to_le_bytes());
        for (tag, permissions, id) in entries {
            value.extend_from_slice(&tag.to_le_bytes());
            value.extend_from_slice(&permissions.to_le_bytes());
            value.extend_from_slice(&id.to_le_bytes());
        }
        value
    }

    #[test]
    fn missing_acls_are_allowed() {
        assert!(!linux_acl_has_disallowed_access(None, None, 1000, false).expect("no ACL"));
        assert!(!linux_acl_has_disallowed_access(None, None, 1000, true).expect("no ACL"));
    }

    #[test]
    fn private_file_rejects_untrusted_named_user_read() {
        let value = acl(&[
            (POSIX_ACL_USER_OBJ, 0x06, u32::MAX),
            (POSIX_ACL_USER, 0x04, 2000),
            (POSIX_ACL_GROUP_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_MASK, 0x04, u32::MAX),
            (POSIX_ACL_OTHER, 0x00, u32::MAX),
        ]);
        assert!(
            linux_acl_has_disallowed_access(Some(&value), None, 1000, false).expect("valid ACL")
        );
    }

    #[test]
    fn directory_allows_untrusted_read_but_rejects_write() {
        let read_acl = acl(&[
            (POSIX_ACL_USER_OBJ, 0x07, u32::MAX),
            (POSIX_ACL_USER, 0x04, 2000),
            (POSIX_ACL_GROUP_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_MASK, 0x04, u32::MAX),
            (POSIX_ACL_OTHER, 0x00, u32::MAX),
        ]);
        assert!(
            !linux_acl_has_disallowed_access(Some(&read_acl), None, 1000, true)
                .expect("read-only ACL")
        );

        let write_acl = acl(&[
            (POSIX_ACL_USER_OBJ, 0x07, u32::MAX),
            (POSIX_ACL_USER, 0x02, 2000),
            (POSIX_ACL_GROUP_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_MASK, 0x02, u32::MAX),
            (POSIX_ACL_OTHER, 0x00, u32::MAX),
        ]);
        assert!(
            linux_acl_has_disallowed_access(Some(&write_acl), None, 1000, true).expect("write ACL")
        );
    }

    #[test]
    fn mask_removes_named_user_access() {
        let value = acl(&[
            (POSIX_ACL_USER_OBJ, 0x07, u32::MAX),
            (POSIX_ACL_USER, 0x07, 2000),
            (POSIX_ACL_GROUP_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_MASK, 0x00, u32::MAX),
            (POSIX_ACL_OTHER, 0x00, u32::MAX),
        ]);
        assert!(
            !linux_acl_has_disallowed_access(Some(&value), None, 1000, false).expect("masked ACL")
        );
    }

    #[test]
    fn untrusted_group_and_other_file_access_is_rejected() {
        let group_acl = acl(&[
            (POSIX_ACL_USER_OBJ, 0x06, u32::MAX),
            (POSIX_ACL_GROUP_OBJ, 0x04, u32::MAX),
            (POSIX_ACL_GROUP, 0x04, 3000),
            (POSIX_ACL_MASK, 0x04, u32::MAX),
            (POSIX_ACL_OTHER, 0x00, u32::MAX),
        ]);
        assert!(
            linux_acl_has_disallowed_access(Some(&group_acl), None, 1000, false)
                .expect("group ACL")
        );

        let other_acl = acl(&[
            (POSIX_ACL_USER_OBJ, 0x06, u32::MAX),
            (POSIX_ACL_GROUP_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_OTHER, 0x04, u32::MAX),
        ]);
        assert!(
            linux_acl_has_disallowed_access(Some(&other_acl), None, 1000, false)
                .expect("other ACL")
        );
    }

    #[test]
    fn current_users_named_file_access_is_trusted() {
        let value = acl(&[
            (POSIX_ACL_USER_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_USER, 0x06, 1000),
            (POSIX_ACL_GROUP_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_MASK, 0x06, u32::MAX),
            (POSIX_ACL_OTHER, 0x00, u32::MAX),
        ]);
        assert!(
            !linux_acl_has_disallowed_access(Some(&value), None, 1000, false)
                .expect("current-user ACL")
        );
    }

    #[test]
    fn default_acl_is_validated_and_child_mode_limits_inherited_access() {
        let default_acl = acl(&[
            (POSIX_ACL_USER_OBJ, 0x07, u32::MAX),
            (POSIX_ACL_USER, 0x07, 2000),
            (POSIX_ACL_GROUP_OBJ, 0x07, u32::MAX),
            (POSIX_ACL_MASK, 0x07, u32::MAX),
            (POSIX_ACL_OTHER, 0x07, u32::MAX),
        ]);
        assert!(
            !linux_acl_has_disallowed_access(None, Some(&default_acl), 1000, true)
                .expect("valid default ACL")
        );

        let inherited_file_acl = acl(&[
            (POSIX_ACL_USER_OBJ, 0x06, u32::MAX),
            (POSIX_ACL_USER, 0x07, 2000),
            (POSIX_ACL_GROUP_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_MASK, 0x00, u32::MAX),
            (POSIX_ACL_OTHER, 0x00, u32::MAX),
        ]);
        assert!(
            !linux_acl_has_disallowed_access(Some(&inherited_file_acl), None, 1000, false)
                .expect("mode-limited child ACL")
        );
    }

    #[test]
    fn standard_acl_without_a_mask_is_valid() {
        let value = acl(&[
            (POSIX_ACL_USER_OBJ, 0x06, u32::MAX),
            (POSIX_ACL_GROUP_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_OTHER, 0x00, u32::MAX),
        ]);
        assert!(parse_posix_acl(&value).is_ok());
    }

    #[test]
    fn malformed_access_and_default_acls_fail_closed() {
        let malformed = [2, 0, 0, 0, 1, 0];
        assert!(parse_posix_acl(&malformed).is_err());
        assert!(linux_acl_has_disallowed_access(Some(&malformed), None, 1000, false).is_err());
        assert!(linux_acl_has_disallowed_access(None, Some(&malformed), 1000, true).is_err());

        let unknown_tag = acl(&[
            (POSIX_ACL_USER_OBJ, 0x06, u32::MAX),
            (0x40, 0x00, u32::MAX),
            (POSIX_ACL_GROUP_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_OTHER, 0x00, u32::MAX),
        ]);
        assert!(parse_posix_acl(&unknown_tag).is_err());
        let missing_mask = acl(&[
            (POSIX_ACL_USER_OBJ, 0x06, u32::MAX),
            (POSIX_ACL_USER, 0x04, 2000),
            (POSIX_ACL_GROUP_OBJ, 0x00, u32::MAX),
            (POSIX_ACL_OTHER, 0x00, u32::MAX),
        ]);
        assert!(parse_posix_acl(&missing_mask).is_err());
    }
}
