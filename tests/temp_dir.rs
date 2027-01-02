// This test binary has its own sequence, with no other callers racing it.
#[path = "../src/temp_dir.rs"]
mod temp_dir;

use std::{fs, io};

#[test]
fn occupied_names_are_never_adopted_or_removed() -> io::Result<()> {
    let root = temp_dir::create_in(&std::env::temp_dir(), "db-owner-test")?;
    let result = (|| {
        let name = |id: u64| root.join(format!("profile-{}-{id:x}", std::process::id()));
        // A previous process using this PID may have occupied earlier names.
        let basename = root.file_name().unwrap().to_str().unwrap();
        let next = u64::from_str_radix(basename.rsplit('-').next().unwrap(), 16).unwrap() + 1;
        let first = name(next);
        fs::create_dir(&first)?;
        let marker = first.join("owner");
        fs::write(&marker, "keep")?;
        let second = temp_dir::create_in(&root, "profile")?;
        assert_eq!(second, name(next + 1));
        fs::remove_dir(&second)?;
        assert_eq!(fs::read_to_string(marker)?, "keep");
        for id in next + 2..next + 2 + 128 {
            fs::create_dir(name(id))?;
        }
        assert_eq!(
            temp_dir::create_in(&root, "profile").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            temp_dir::create_in(&second, "missing").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        Ok(())
    })();
    fs::remove_dir_all(root)?;
    result
}
