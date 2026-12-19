use std::{env, path::PathBuf, process::Command};

fn run(command: &mut Command) {
    assert!(
        command.status().is_ok_and(|status| status.success()),
        "{command:?} failed"
    );
}

fn main() {
    println!("cargo:rerun-if-changed=vfs.c");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let guest = os == "none";
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let source = root.join("../../sqlite");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed={}", source.display());
    run(Command::new("make")
        .current_dir(&out)
        .arg("-f")
        .arg(source.join("Makefile.linux-generic"))
        .arg("sqlite3.c"));
    let (cc, ar) = if guest {
        ("x86_64-elf-gcc", "x86_64-elf-ar")
    } else {
        ("cc", "ar")
    };
    let mut flags = vec!["-Os", "-DSQLITE_OMIT_LOAD_EXTENSION"];
    let mut sources = vec![out.join("sqlite3.c"), root.join("vfs.c")];
    let mut objects = vec!["vfs.o", "sqlite3.o"];
    if guest {
        println!("cargo:rerun-if-changed=guest-include");
        println!("cargo:rerun-if-changed=homebrewlibc.c");
        sources.push(root.join("homebrewlibc.c"));
        objects.push("homebrewlibc.o");
        flags.extend([
            "-ffreestanding",
            "-mno-red-zone",
            "-fno-builtin",
            "-fno-tree-loop-distribute-patterns",
            "-fno-tree-vectorize",
            "-fno-stack-protector",
            "-ffunction-sections",
            "-fdata-sections",
            "-DSQLITE_OS_OTHER=1",
            "-DSQLITE_THREADSAFE=0",
            "-DSQLITE_ZERO_MALLOC",
            "-DSQLITE_ENABLE_MEMSYS5",
            "-DSQLITE_OMIT_LOCALTIME",
            "-DSQLITE_TEMP_STORE=3",
            "-DSQLITE_OMIT_WAL",
            "-DNDEBUG",
        ]);
    } else {
        assert_eq!(
            env::var("HOST").unwrap(),
            env::var("TARGET").unwrap(),
            "sqlite-vfs builds for the native host or the guest"
        );
    }
    let mut compile = Command::new(cc);
    compile.current_dir(&out).args(&flags).arg("-I").arg(&out);
    if guest {
        compile.arg("-isystem").arg(root.join("guest-include"));
    }
    run(compile.arg("-c").args(sources));
    run(Command::new(ar)
        .current_dir(&out)
        .args(["crs", "libblockvfs.a"])
        .args(objects));

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=blockvfs");
    if os == "linux" {
        for library in ["m", "dl", "pthread"] {
            println!("cargo:rustc-link-lib={library}");
        }
    }
}
