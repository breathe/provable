//! The NixOS and Home Manager modules, by real Nix.

use super::*;

/// Real Nix: a NixOS machine that deploys what its own target's
/// channel names (`provable.deploy`). The machine asks the channel each time
/// it looks and switches to nothing itself; the deployment has the units any deployment
/// has, and its program tells `provable deploy want` the channel, the offer and the keys.
#[test]
fn real_nix_a_nixos_machine_deploys_what_a_channel_names_with_no_lock_to_move() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let here = tempfile::tempdir().unwrap();
    let evaluate = || {
        let expression = format!(
            r#"let
  evaluated = import ({nixpkgs} + "/nixos/lib/eval-config.nix") {{
    system = "x86_64-linux";
    modules = [
      {helpers}/nixos.nix
      ({{ pkgs, ... }}: {{
        networking.hostName = "box";
        provable.package = pkgs.hello;
        provable.user = "me";
        provable.routes = "/etc/routes.json";
        provable.projects.configuration = {{
          url = "https://git.example/me/configuration";
          signedBy = [ "ssh-ed25519 AAAA" "mldsa65 BBBB" ];
        }};
        provable.binaryCache = {{ url = "https://cache.example/nix"; readAuthority = "cache-read"; }};
        provable.deploy.system = {{
          project = "configuration";
          target = "box";
          command = "/bin/switch-to";
          verify = "/bin/runs";
          verifyInterval = 7200;
        }};
      }})
    ];
  }};
  config = evaluated.config;
  lib = evaluated.pkgs.lib;
  package = name: builtins.head (builtins.filter (p: p.name == name) config.environment.systemPackages);
in {{
  failed = map (a: a.message) (builtins.filter (a: !a.assertion && lib.hasPrefix "provable" a.message) config.assertions);
  all = (package "provable-look").text;
  program = (package "provable-deploy-system").text;
  start = config.systemd.user.services.provable-deploy-system.serviceConfig.ExecStart;
  path = config.systemd.user.paths.provable-deploy-system.pathConfig;
  timer = config.systemd.user.timers.provable-deploy-system.timerConfig;
  looks = config.systemd.user.timers.provable-look.timerConfig.OnUnitActiveSec;
  sudo = builtins.filter (rule: rule.users == [ "me" ]) config.security.sudo.extraRules;
}}"#,
            helpers = helpers.display()
        );
        let json = run_in(
            here.path(),
            "nix",
            &[
                "--extra-experimental-features",
                "nix-command flakes",
                "eval",
                "--impure",
                "--json",
                "--expr",
                &expression,
            ],
        );
        serde_json::from_str::<serde_json::Value>(&json).unwrap()
    };
    let declared = evaluate();
    let bin = "/run/current-system/sw/bin";
    assert_eq!(declared["failed"], serde_json::json!([]));

    // Each look asks the channel, and switches to nothing itself.
    let all = declared["all"].as_str().unwrap();
    assert!(
        all.contains(&format!("{bin}/provable-deploy-system want || true")),
        "{all}"
    );
    assert!(!all.contains("--switch"), "{all}");
    assert_eq!(declared["looks"], 30);

    // What `want` is told: the channel and what of it, the keys, and where this machine
    // fetches from; nothing of a commit or a path, which the channel says.
    let program = declared["program"].as_str().unwrap();
    for told in [
        "deploy want system --channel https://git.example/me/configuration --target box --offer system",
        "--system x86_64-linux --project configuration --signed-by 'ssh-ed25519 AAAA' --signed-by 'mldsa65 BBBB' \
         --from https://cache.example/nix --cache-authority cache-read --command /bin/switch-to",
        "--verify /bin/runs --routes /etc/routes.json",
    ] {
        assert!(program.contains(told), "{told}: {program}");
    }
    assert!(
        !program.contains("--commit") && !program.contains("--path"),
        "{program}"
    );

    // Its units are a deployment's: started while it is pending, and to verify.
    assert_eq!(
        declared["start"],
        format!("{bin}/provable-deploy-system run --agent --no-observe")
    );
    assert_eq!(
        declared["path"]["PathExists"],
        "%h/.local/state/provable-deploy/system/pending"
    );
    assert_eq!(declared["timer"]["OnUnitActiveSec"], 7200);
    // The user may still run the one command as root, which the deployment's command calls.
    assert_eq!(
        declared["sudo"][0]["commands"][0]["command"],
        format!("{bin}/provable-switch")
    );
}

/// Real Nix: a machine whose collector its one user may ask has its own work watched, and
/// says so to the programs that do it. One with no collector, or whose user may not ask it,
/// does not, and neither does one that says it is not to.
#[test]
fn real_nix_a_machine_with_a_collector_watches_its_own_work_unless_told_not_to() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let helpers = helpers.display();
    let expression = format!(
        r#"let
  observes = more: (import ({nixpkgs} + "/nixos/lib/eval-config.nix") {{
    system = "x86_64-linux";
    modules = [ {helpers}/nixos.nix {{ provable.user = "me"; }} ] ++ more;
  }}).config.provable.observe;
  collector = users: [ {helpers}/collector.nix {{ provable.collector = {{ enable = true; inherit users; }}; }} ];
in [
  (observes [ ])
  (observes [ {helpers}/collector.nix ])
  (observes (collector [ "me" ]))
  (observes (collector [ "another" ]))
  (observes (collector [ "me" ] ++ [ {{ provable.observe = false; }} ]))
]"#
    );
    let output = std::process::Command::new("nix")
        .args(["--extra-experimental-features", "nix-command flakes"])
        .args(["eval", "--impure", "--json", "--expr", &expression])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let observes: Vec<bool> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(observes, [false, false, true, false, false]);
}

/// Real Nix: the NixOS module evaluates in a NixOS configuration, for a Linux machine. The
/// machine's one user gets a unit that looks and one for each deployment, started through
/// the current system, and may run exactly one command as root.
#[test]
fn real_nix_the_nixos_module_runs_as_one_user_with_one_root_command() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let here = tempfile::tempdir().unwrap();
    let expression = format!(
        r#"let
  evaluated = import ({nixpkgs} + "/nixos/lib/eval-config.nix") {{
    system = "x86_64-linux";
    modules = [
      {helpers}/nixos.nix
      ({{ pkgs, ... }}: {{
        networking.hostName = "box";
        provable.package = pkgs.hello;
        provable.user = "me";
        provable.flake.path = "/home/me/configuration";
        # One input is as its project is declared, the other names a project of its own name
        # that nothing signs.
        provable.projects = {{
          app = {{ url = "https://host/owner/app"; signedBy = [ "ssh-ed25519 AAAA" ]; }};
          dep = {{ url = "https://host/owner/dep"; signedBy = [ "ssh-ed25519 AAAA" ]; }};
          other = {{ url = "https://host/owner/other"; signedBy = [ ]; }};
          far = {{ url = "/srv/git/far"; signedBy = [ "ssh-ed25519 AAAA" ]; }};
        }};
        provable.deploy.app = {{
          project = "app";
          command = "/bin/install-app";
          verify = "/bin/verify-app"; verifyInterval = 7200;
        }};
        provable.deploy.stack = {{
          path = "/nix/store/x-stack"; commit = "c0ffee"; command = "/bin/apply-stack";
          verify = "/bin/verify-stack";
        }};
        provable.gate.tool = {{
          path = "/home/me/tool";
          inputs.dep = {{ }};
          inputs.other.target = "release";
          wait = 120;
        }};
        provable.prove.far = {{ }};
        provable.hint.listen = "100.64.0.7:7411";
        provable.observe = true;
      }})
    ];
  }};
  config = evaluated.config;
  unit = u: {{
    condition = u.unitConfig.ConditionUser or null;
    after = [ (u.unitConfig.OnSuccess or null) (u.unitConfig.OnFailure or null) ];
    restarted = u.restartIfChanged or null;
    start = u.serviceConfig.ExecStart or null;
    path = u.pathConfig or null;
    timer = u.timerConfig or null;
    wantedBy = u.wantedBy;
  }};
  ours = builtins.mapAttrs (_: unit);
  named = set: evaluated.pkgs.lib.filterAttrs (n: _: evaluated.pkgs.lib.hasPrefix "provable-" n) set;
  programs = builtins.filter (evaluated.pkgs.lib.hasPrefix "provable-") (map (p: p.name) config.environment.systemPackages);
  package = name: builtins.head (builtins.filter (p: p.name == name) config.environment.systemPackages);
in {{
  services = ours (named config.systemd.user.services);
  paths = ours (named config.systemd.user.paths);
  timers = ours (named config.systemd.user.timers);
  sockets = builtins.mapAttrs (_: socket: {{
    inherit (socket) listenStreams wantedBy;
    free = socket.socketConfig.FreeBind;
    condition = socket.unitConfig.ConditionUser;
  }}) (named config.systemd.user.sockets);
  all = (package "provable-look").text;
  gate = (package "provable-gate-tool").text;
  prove = (package "provable-prove-far").text;
  sudo = builtins.filter (rule: rule.users == [ "me" ]) config.security.sudo.extraRules;
  inherit programs;
  want = (package "provable-deploy-want").text;
  stack = (package "provable-deploy-stack").text;
  asking = (package "provable-deploy-app").text;
}}"#,
        helpers = helpers.display()
    );
    let json = run_in(
        here.path(),
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "eval",
            "--impure",
            "--json",
            "--expr",
            &expression,
        ],
    );
    let declared: serde_json::Value = serde_json::from_str(&json).unwrap();
    let bin = "/run/current-system/sw/bin";

    // Told to look, the looking unit starts: the socket of its name is the user's service
    // manager's, bound whether or not the address is there yet, and no unit of provable's
    // runs to listen. The program takes what waits on the descriptor it is handed, before
    // it looks.
    assert_eq!(
        declared["sockets"],
        serde_json::json!({ "provable-look": {
            "listenStreams": ["100.64.0.7:7411"], "wantedBy": ["default.target"], "free": true, "condition": "me",
        } })
    );
    // The socket cannot be started while its unit runs: each run of the unit ends by
    // starting it.
    assert_eq!(
        declared["services"]["provable-look"]["after"],
        serde_json::json!([["provable-look.socket"], ["provable-look.socket"]])
    );
    let all = declared["all"].as_str().unwrap();
    let asks = all.find(&format!("{bin}/provable-deploy-app want || true"));
    assert!(
        all.contains("LISTEN_FDS") && all.contains("hint drain <&3") && asks.is_some() && all.find("hint drain") < asks,
        "{all}"
    );
    // One command as root, and no other: the program that switches to a built system.
    assert_eq!(
        declared["sudo"],
        serde_json::json!([{
            "users": ["me"],
            "commands": [{ "command": format!("{bin}/provable-switch"), "options": ["NOPASSWD"] }],
            "groups": [], "host": "ALL", "runAs": "ALL:ALL",
        }]),
        "{:#}",
        declared["sudo"]
    );
    assert_eq!(
        declared["programs"],
        serde_json::json!([
            "provable-switch",
            "provable-deploy-want",
            "provable-look",
            "provable-prove-far",
            "provable-gate-tool",
            "provable-deploy-app",
            "provable-deploy-stack"
        ])
    );
    // The look asks the channels and runs no turn of a gate: a gate elsewhere that waits
    // for this machine does not wait behind a repository's checks. Only a deployment that
    // asks a channel is asked: one of the configuration's own content is told what it wants
    // by a switch.
    assert!(
        !all.contains("provable-gate-") && !all.contains("provable-deploy-stack"),
        "{all}"
    );
    // Nor does it prove what another machine asked for, which can take an hour: it starts
    // the unit that does and goes on. Nothing else starts that unit.
    assert!(
        all.contains("/bin/systemctl --user start --no-block provable-prove-far.service || true")
            && !all.contains("/bin/provable-prove-far"),
        "{all}"
    );
    assert!(
        declared["timers"].get("provable-prove-far").is_none(),
        "{:#}",
        declared["timers"]
    );
    // A repository gated here is one job, which asks for its turn among the machine's jobs
    // before its work and holds the repository's checkout: at most the machine's capacity
    // run at a time, and it asks again at its next start. Its turn is one command, whole
    // on one line, told the checkout, the branch and each input with the keys its channel
    // must carry.
    let gate = declared["gate"].as_str().unwrap();
    assert!(
        gate.contains(
            "machine turn gate-tool --holds /home/me/tool --capacity 2 --interval 60 -- \"$0\" --in-turn || status=$?"
        ) && !gate.contains("--asked"),
        "{gate}"
    );
    assert!(
        gate.contains(
            "provable gate --flake /home/me/tool --remote origin --branch main --target main --wait 120 --observe \
             --input dep --channel main --project dep --signed-by 'ssh-ed25519 AAAA' --input other --channel release \
             --project other || status=$?"
        ),
        "{gate}"
    );
    assert!(gate.find("machine turn") < gate.find("provable gate --flake"), "{gate}");
    // A machine that has what it runs of itself watched says so to each program that runs
    // checks.
    let prove = declared["prove"].as_str().unwrap();
    assert!(
        prove.contains("machine answer far ") && prove.contains(" --observe "),
        "{prove}"
    );
    // A unit starts with a bare PATH, so the program brings every command its turn runs:
    // without `curl`, what the channel holds is never said in a binary cache that is an
    // object store, and a collection of that cache does not know to keep it.
    let brought = gate.lines().find(|line| line.contains("export PATH=")).unwrap();
    for tool in ["-coreutils-", "-git-minimal-", "-openssh-", "-curl-"] {
        assert!(brought.contains(tool), "the gate's program brings no {tool}: {brought}");
    }

    // Each unit is the one user's, and starts its program through the current system. None is
    // started again by a switch: the one that runs the switch would wait for itself.
    let services = &declared["services"];
    for (name, start) in [
        ("provable-look", format!("{bin}/provable-look")),
        ("provable-gate-tool", format!("{bin}/provable-gate-tool")),
        ("provable-prove-far", format!("{bin}/provable-prove-far")),
        (
            "provable-deploy-app",
            format!("{bin}/provable-deploy-app run --agent --observe"),
        ),
        (
            "provable-deploy-stack",
            format!("{bin}/provable-deploy-stack run --agent --observe"),
        ),
        ("provable-deploy-want", format!("{bin}/provable-deploy-want")),
    ] {
        assert_eq!(services[name]["start"], start, "{name}");
        assert_eq!(services[name]["condition"], "me", "{name}");
        assert_eq!(services[name]["restarted"], false, "{name}");
    }
    assert_eq!(services.as_object().unwrap().len(), 6, "{services:#}");
    // Each job runs once the user's manager has started and on its own interval, by a
    // timer, and watches no folder: none of them, and no deployment, is part of the user's
    // default target, which a switch waits for.
    assert!(
        declared["paths"].get("provable-look").is_none(),
        "{:#}",
        declared["paths"]
    );
    assert_eq!(
        declared["timers"]["provable-look"]["timer"],
        serde_json::json!({ "OnStartupSec": 5, "OnUnitActiveSec": 30 })
    );
    assert_eq!(
        declared["timers"]["provable-gate-tool"]["timer"],
        serde_json::json!({ "OnStartupSec": 5, "OnUnitActiveSec": 60 })
    );
    for name in [
        "provable-look",
        "provable-gate-tool",
        "provable-deploy-app",
        "provable-deploy-stack",
    ] {
        assert_eq!(services[name]["wantedBy"], serde_json::json!([]), "{name}");
        assert_eq!(
            declared["timers"][name]["wantedBy"],
            serde_json::json!(["default.target"]),
            "{name}"
        );
    }
    // A deployment runs while it is pending, and its verify on its interval.
    assert_eq!(
        declared["paths"]["provable-deploy-app"]["path"],
        serde_json::json!({ "PathExists": "%h/.local/state/provable-deploy/app/pending" })
    );
    assert_eq!(
        declared["timers"]["provable-deploy-app"]["timer"],
        serde_json::json!({ "OnStartupSec": 5, "OnUnitActiveSec": 7200 })
    );
    // A switch tells a deployment of the configuration's own content what it wants, as of
    // the configuration's checkout, and no deployment of a project.
    let want = declared["want"].as_str().unwrap();
    assert!(
        want.contains("/bin/provable-deploy-stack want") && !want.contains("provable-deploy-app"),
        "{want}"
    );
    let stack = declared["stack"].as_str().unwrap();
    assert!(
        stack.contains(
            "deploy want stack --target main --path /nix/store/x-stack --repository /home/me/configuration --command \
             /bin/apply-stack"
        ) && stack.contains("--verify /bin/verify-stack --commit c0ffee \"$@\""),
        "{stack}"
    );
    // And one that asks a channel asks it where it is published, for this machine's system.
    let asking = declared["asking"].as_str().unwrap();
    assert!(
        asking.contains(
            "deploy want app --channel https://host/owner/app --target main --offer app --system x86_64-linux"
        ) && asking.contains("--signed-by 'ssh-ed25519 AAAA'"),
        "{asking}"
    );
}

/// Real Nix: the root command switches to a built NixOS system and to nothing else. It
/// refuses, before it changes anything, what is not a store path, what is reached through a
/// link, and a store path that is no system.
#[test]
fn real_nix_the_switch_command_takes_only_a_built_system() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let here = tempfile::tempdir().unwrap();
    let system = NixCli.system().unwrap();
    let expression = format!(
        "import {}/switch.nix {{ pkgs = import {nixpkgs} {{ system = {system:?}; }}; }}",
        helpers.display()
    );
    let built = run_in(
        here.path(),
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &expression,
        ],
    );
    let program = Path::new(built.trim()).join("bin/provable-switch");
    let refused = |arguments: &[&str]| {
        let output = std::process::Command::new(&program).args(arguments).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{arguments:?}: {output:?}");
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    assert!(refused(&[]).contains("usage"));
    assert!(refused(&["/nix/store/does-not-exist"]).contains("is not there"));
    // A folder outside the store that looks like a system.
    let fake = here.path().join("system/bin");
    fs::create_dir_all(&fake).unwrap();
    fs::write(fake.join("switch-to-configuration"), "#!/bin/sh\ntouch \"$0.ran\"\n").unwrap();
    fs::set_permissions(
        fake.join("switch-to-configuration"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let outside = here.path().canonicalize().unwrap().join("system");
    assert!(refused(&[outside.to_str().unwrap()]).contains("is not a store path"));
    // A store path with something after it, and one that is no system: the program itself.
    let inside = format!("{}/bin/..", built.trim());
    assert!(refused(&[&inside]).contains("is not a store path"));
    assert!(refused(&[built.trim()]).contains("is not a NixOS system"));
    assert!(!fake.join("switch-to-configuration.ran").exists());
}

/// Real Nix: a machine's routes are generated from the flake's declared authorities
/// (`lib.routes`): a hardware route for each key the machine holds, where `sync` makes it,
/// and none for another machine's; the machine's other routes beside them. provable reads
/// what it gives as a routes file. And `lib.pin` reads a pin from the lock, refusing a name
/// the lock does not have.
#[test]
fn real_nix_routes_and_pins_are_read_from_the_declared_authorities() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let work = tempfile::tempdir().unwrap();
    let lock = work.path().join("authorities.lock");
    fs::write(
        &lock,
        r#"{"version":1,"authorities":{"root":{"holder":"mac","algorithm":"mldsa65","presence":true,"public":"mldsa65 QUJD"}}}"#,
    )
    .unwrap();
    let eval = |expression: &str| {
        let whole = format!(
            "let plib = import {}/lib.nix {{ lib = import {nixpkgs}/lib; }}; in {expression}",
            helpers.display()
        );
        let output = nix_in(&helpers, &["eval", "--impure", "--json", "--expr", &whole]);
        match output.status.success() {
            true => Ok(String::from_utf8(output.stdout).unwrap()),
            false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
        }
    };
    let routes = eval(
        r#"plib.routes {
          authorities = {
            root = { holder = "mac"; algorithm = "mldsa65"; presence = true; };
            channel = { holder = "mac"; };
            theirs = { holder = "box"; algorithm = "mldsa65"; };
          };
          machine = "mac"; helper = "/bin/provable-key"; keys = "/home/me/keys";
          extra.cache-read = { form = "sealed"; source = "/home/me/keys/cache.sealed"; };
        }"#,
    )
    .unwrap();
    let file = work.path().join("routes.json");
    fs::write(&file, &routes).unwrap();
    let read = provable_trust::Routes::read(&file).unwrap();
    assert_eq!(read.helper.as_ref().unwrap().program, Path::new("/bin/provable-key"));
    let route = |name: &str| read.route(name).map(|route| (route.form, route.source.clone()));
    assert_eq!(
        route("root"),
        Some((
            provable_trust::Form::Hardware,
            PathBuf::from("/home/me/keys/root.handle")
        ))
    );
    assert_eq!(
        route("channel"),
        Some((
            provable_trust::Form::Hardware,
            PathBuf::from("/home/me/keys/channel.handle")
        ))
    );
    assert_eq!(
        route("cache-read").map(|(form, _)| form),
        Some(provable_trust::Form::Sealed)
    );
    assert_eq!(route("theirs"), None);

    let pin = |name: &str| eval(&format!("plib.pin {} {name:?}", lock.display()));
    assert_eq!(pin("root").unwrap().trim(), "\"mldsa65 QUJD\"");
    assert!(pin("absent").unwrap_err().contains("has no authority absent"));
}

/// Real Nix: the NixOS module for root declares what the root service reads
/// (`/etc/provable/root.json`: the machine, its pinned keys, its scopes and its grants'
/// limit), the service that serves it as root on a socket only the group of those who may
/// ask can reach, and that group. A key that is no ML-DSA-65 key, or a grant limit past a
/// day, is refused; a machine that does not enable it declares nothing. NixOS's own options
/// are stood in for.
#[test]
fn real_nix_the_root_module_declares_the_service_and_what_it_reads() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let system = NixCli.system().unwrap();
    let evaluated = |root: &str| -> Result<serde_json::Value, String> {
        let expression = format!(
            r#"let
  pkgs = import {nixpkgs} {{ system = {system:?}; }};
  lib = pkgs.lib;
  any = lib.mkOption {{ type = lib.types.attrsOf lib.types.anything; default = {{ }}; }};
  nixos = {{
    options.networking.hostName = lib.mkOption {{ type = lib.types.str; default = "box"; }};
    options.environment.etc = any;
    options.users.groups = any;
    options.systemd.services = any;
  }};
  config = (lib.evalModules {{
    specialArgs = {{ inherit pkgs; }};
    modules = [ nixos {helpers}/root.nix {{
      provable.root = {root};
      provable.root.package = pkgs.writeShellScriptBin "provable" "";
    }} ];
  }}).config;
in {{
  declared = config.environment.etc."provable/root.json".text or null;
  groups = config.users.groups;
  service = config.systemd.services.provable-root or null;
}}"#,
            helpers = helpers.display()
        );
        let output = nix_in(&helpers, &["eval", "--impure", "--json", "--expr", &expression]);
        match output.status.success() {
            true => Ok(serde_json::from_slice(&output.stdout).unwrap()),
            false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
        }
    };
    let declared = evaluated(
        r#"{ enable = true; approvedBy = [ "mldsa65 QUJD" ]; users = [ "me" ];
             scopes.services = [ "/run/current-system/sw/bin/systemctl restart *" ]; grantLimit = 3600; }"#,
    )
    .unwrap();
    let read: crate::root::Config = serde_json::from_str(declared["declared"].as_str().unwrap()).unwrap();
    assert_eq!(
        read,
        crate::root::Config {
            machine: "box".into(),
            approved_by: vec!["mldsa65 QUJD".into()],
            scopes: [(
                "services".to_owned(),
                vec!["/run/current-system/sw/bin/systemctl restart *".to_owned()]
            )]
            .into(),
            grant_limit: 3600,
        }
    );
    assert_eq!(
        declared["groups"]["provable-root"]["members"],
        serde_json::json!(["me"])
    );
    let service = &declared["service"]["serviceConfig"];
    assert!(
        service["ExecStart"]
            .as_str()
            .unwrap()
            .ends_with("/bin/provable root serve --config /etc/provable/root.json --state /var/lib/provable-root --socket /run/provable/root.sock"),
        "{service}"
    );
    assert_eq!(
        (&service["StateDirectoryMode"], &service["RuntimeDirectory"]),
        (&serde_json::json!("0700"), &serde_json::json!("provable"))
    );
    assert!(
        service["ExecStartPost"]
            .as_str()
            .unwrap()
            .contains("chgrp provable-root /run/provable/root.sock")
    );
    // Refused: a key of another kind, a grant longer than a day.
    let refused = evaluated(r#"{ enable = true; approvedBy = [ "ssh-ed25519 AAAA" ]; }"#).unwrap_err();
    assert!(refused.contains("approvedBy"), "{refused}");
    let refused = evaluated(r#"{ enable = true; approvedBy = [ "mldsa65 QUJD" ]; grantLimit = 86401; }"#).unwrap_err();
    assert!(refused.contains("grantLimit"), "{refused}");
    // Not enabled: nothing.
    let none = evaluated("{ }").unwrap();
    assert_eq!((none["declared"].is_null(), none["service"].is_null()), (true, true));
}

/// Real Nix: where an older home-manager would start launchd agents through `/bin/sh` (no
/// `waitForNixStore` option), `provable.namedAgents = true` has provable install them itself
/// under their own names (none in `launchd.agents`), and `named_agents.nix` builds a launcher
/// program and property list for each agent.
#[test]
fn real_nix_named_agents_installs_each_agent_under_its_own_name() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let system = NixCli.system().unwrap();
    let expression = format!(
        r#"let
  pkgs = import {nixpkgs} {{ system = {system:?}; }};
  lib = pkgs.lib // {{ hm.dag = {{
    entryBefore = before: data: {{ inherit before data; }};
    entryBetween = before: after: data: {{ inherit before after data; }};
    entryAfter = after: data: {{ inherit after data; }};
  }}; }};
  any = lib.mkOption {{ type = lib.types.attrsOf lib.types.anything; default = {{ }}; }};
  home = {{
    options.home.packages = lib.mkOption {{ type = lib.types.listOf lib.types.package; default = [ ]; }};
    options.home.homeDirectory = lib.mkOption {{ type = lib.types.str; }};
    options.home.activation = any;
    options.xdg.configFile = any;
    options.launchd.agents = any;
    options.assertions = lib.mkOption {{ type = lib.types.listOf lib.types.anything; default = [ ]; }};
  }};
  own = (lib.evalModules {{
    specialArgs = {{ inherit pkgs lib; }};
    modules = [ home {helpers}/home_manager.nix {{
      home.homeDirectory = "/home/me";
      provable.projects.other = {{ url = "/other"; signedBy = [ ]; }};
      provable.deploy.tool = {{ project = "other"; command = "/bin/install-tool"; }};
      provable.package = pkgs.writeShellScriptBin "provable" "";
      provable.hint.listen = "127.0.0.1:7411";
      provable.namedAgents = true;
    }} ];
  }}).config;
in {{
  agents = builtins.attrNames own.launchd.agents;
  inherit (own.home.activation.provableAgents) after data;
}}"#,
        helpers = helpers.display()
    );
    let output = nix_in(&helpers, &["eval", "--impure", "--json", "--expr", &expression]);
    assert!(output.status.success(), "{output:?}");
    let named: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(named["agents"], serde_json::json!([]));
    assert_eq!(named["after"], serde_json::json!(["setupLaunchAgents"]));
    let script = named["data"].as_str().unwrap();
    assert!(
        // Loaded and unloaded by provable's own restart, which confirms each stage: the
        // activation itself tells launchd nothing.
        script.contains("service restart launchd \"provable.$name\"")
            && script.contains("service remove launchd \"provable.$name\"")
            && !script.contains("launchctl bootstrap")
            && !script.contains("launchctl bootout"),
        "{script}"
    );
    // What it installs, built: a program and a property list for each agent.
    let built = nix_in(
        Path::new("/"),
        &[
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &format!(
                r#"let pkgs = import {nixpkgs} {{ system = {system:?}; }}; in
                   (import {}/named_agents.nix {{ inherit pkgs; lib = pkgs.lib; }} {{
                     home = "/home/me";
                     provable = "/nix/store/x-provable";
                     agents = {{
                       provable-look = {{
                         ProgramArguments = [ "/home/me/.nix-profile/bin/provable-look" ];
                         StartInterval = 30;
                         RunAtLoad = true;
                       }};
                       provable-deploy-app = {{
                         ProgramArguments = [ "/home/me/.nix-profile/bin/provable-deploy-app" "run" ];
                         KeepAlive = true;
                       }};
                     }};
                   }}).declared"#,
                helpers.display()
            ),
        ],
    );
    assert!(built.status.success(), "{built:?}");
    let installed = String::from_utf8(built.stdout).unwrap();
    let installed = installed.trim();
    let names = |folder: &str| {
        let mut names: Vec<String> = fs::read_dir(Path::new(installed).join(folder))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    assert_eq!(names("entries"), ["provable-deploy-app", "provable-look"]);
    assert_eq!(
        names("plists"),
        ["provable.provable-deploy-app.plist", "provable.provable-look.plist"]
    );
    let plist = fs::read_to_string(Path::new(installed).join("plists/provable.provable-look.plist")).unwrap();
    assert!(
        plist.contains("<string>provable.provable-look</string>")
            && plist.contains("<string>/home/me/Library/Application Support/provable/agents/provable-look</string>")
            && plist.contains("StartInterval"),
        "{plist}"
    );
    let entry = fs::read_to_string(Path::new(installed).join("entries/provable-look")).unwrap();
    assert!(
        entry.contains("/bin/wait4path /nix/store && exec /home/me/.nix-profile/bin/provable-look"),
        "{entry}"
    );
}

/// A deployment's program is started by launchd with its bare `PATH` (`/usr/bin:/bin:…`),
/// where Nix is not: a deployment that fetches its path calls `nix-store`, so the program
/// finds Nix where the installer puts it, as the builder, taker and due programs
/// do. Real Nix builds the real program, with a provable that says what it was given.
#[test]
fn real_nix_a_deployments_program_finds_nix_under_launchds_path() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let system = NixCli.system().unwrap();
    let expression = format!(
        r#"let
  pkgs = import {nixpkgs} {{ system = {system:?}; }};
  provable = pkgs.writeShellScriptBin "provable" ''echo "$PATH"'';
in import {helpers}/deploy.nix {{ inherit pkgs; inherit (pkgs) lib; }} {{
  name = "app"; package = provable; routes = null; binaryCache = null; log = null;
  repository = "/repo";
  deployment = {{
    project = null; path = "/nix/store/x"; target = "main"; commit = null; command = "/bin/apply";
    timeout = 1; retryInterval = 1; verify = null; approvedBy = [ ]; approveAuthority = null; service = null;
  }};
}}"#,
        helpers = helpers.display()
    );
    let built = run_in(
        &helpers,
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &expression,
        ],
    );
    let output = std::process::Command::new(Path::new(built.trim()).join("bin/provable-deploy-app"))
        .arg("status")
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let path = String::from_utf8(output.stdout).unwrap();
    assert!(
        path.trim()
            .split(':')
            .any(|dir| dir == "/nix/var/nix/profiles/default/bin"),
        "{path}"
    );
}

/// Real Nix and real home-manager, the one provable's flake locks: a home configuration that imports
/// the module evaluates whole, down to its activation package, with the program that looks in its
/// packages and an agent that macOS shows under its own name, not as "sh".
#[test]
fn real_nix_the_home_manager_module_evaluates_in_home_manager() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let system = NixCli.system().unwrap();
    let home_manager = std::env::var("PROVABLE_TEST_HOME_MANAGER")
        .expect("PROVABLE_TEST_HOME_MANAGER names a home-manager source; the development shell sets it");
    let expression = format!(
        r#"let
  pkgs = import {nixpkgs} {{ system = {system:?}; }};
  home = (import {home_manager}/lib {{ inherit (pkgs) lib; }}).homeManagerConfiguration {{
    inherit pkgs;
    modules = [ {helpers}/home_manager.nix {{
      home.username = "me";
      home.homeDirectory = "/Users/me";
      home.stateVersion = "25.05";
      provable.flake.path = "/consumer";
      provable.package = pkgs.writeShellScriptBin "provable" "";
      # It deploys something of its own, which holds until a pinned key approves.
      provable.deploy.stack = {{
        path = "/nix/store/x-stack"; command = "/bin/apply-stack"; retryInterval = 900;
        verify = "/bin/verify-stack"; verifyInterval = 7200;
        approvedBy = [ "mldsa65 AAAA" ]; approveAuthority = "approver";
        # It replaces a program that stays running, which provable then stops and starts.
        service = {{
          label = "org.example.stack";
          program = "/Applications/Stack.app/Contents/MacOS/Stack";
          agent = {{ ProgramArguments = [ "/Applications/Stack.app/Contents/MacOS/Stack" ]; KeepAlive = true; }};
          health = [ "/Applications/Stack.app/Contents/MacOS/Stack" "health" ];
          healthDelay = 3; healthWithin = 20;
        }};
      }};
      # What it follows, each said once.
      provable.projects = {{
        tool = {{ url = "/srv/git/tool"; signedBy = [ "ssh-ed25519 AAAA someone" ]; }};
        dep = {{ url = "https://git.example/me/dep"; signedBy = [ ]; }};
        other = {{ url = "https://git.example/me/other"; signedBy = [ ]; }};
        configuration = {{ url = "https://git.example/me/configuration"; signedBy = [ ]; }};
      }};
      # And proves for one whose gate asks, when it does.
      provable.prove.tool = {{ }};
      # And gates three repositories: two take one input, a third takes another and that
      # one too.
      provable.gate.one = {{ path = "/Users/me/one"; inputs.dep = {{ }}; }};
      provable.gate.two = {{ path = "/Users/me/two"; inputs.dep = {{ }}; }};
      provable.gate.three = {{ path = "/Users/me/three"; inputs.other = {{ }}; }};
      # And is told to look, on an address of its own.
      provable.hint.listen = "127.0.0.1:7411";
      # And collects a binary cache, as an authority that may delete from it.
      provable.binaryCache = {{ url = "s3://cache?endpoint=http://cache.example"; collectAuthority = "cache-collect"; }};
      # And deploys what a channel names, with no input that names the channel.
      provable.deploy.home = {{
        project = "configuration"; target = "mac"; command = "/bin/activate";
        # Its verify observes the machine, so launchd starts it, where there is one (the
        # module refuses it elsewhere).
        verify = "/bin/look-around"; verifyDetached = pkgs.stdenv.hostPlatform.isDarwin;
        # It replaces a program that stays running, as any deployment may.
        service = {{ label = "org.example.home"; agent = {{ ProgramArguments = [ "/bin/home" ]; }}; }};
      }};
    }} ];
  }};
  agent = home.config.launchd.agents.provable-look;
  deployAgent = home.config.launchd.agents.provable-deploy-stack;
  none = (import {home_manager}/lib {{ inherit (pkgs) lib; }}).homeManagerConfiguration {{
    inherit pkgs;
    modules = [ {helpers}/home_manager.nix {{
      home.username = "me";
      home.homeDirectory = "/Users/me";
      home.stateVersion = "25.05";
    }} ];
  }};
in {{
  generation = home.activationPackage.drvPath;
  enabled = home.config.launchd.enable;
  inherit (agent) waitForNixStore;
  inherit (agent.config) Label ProgramArguments RunAtLoad StandardOutPath;
  watches = agent.config.WatchPaths or null;
  none = none.config.launchd.agents;
  programs = builtins.filter (name: pkgs.lib.hasPrefix "provable" name)
    (map (package: package.name) home.config.home.packages);
  hint = {{ inherit (agent.config) Sockets inetdCompatibility; }};
  agents = builtins.filter (name: pkgs.lib.hasPrefix "provable-" name && !pkgs.lib.hasPrefix "provable-deploy-" name)
    (builtins.attrNames home.config.launchd.agents);
  look = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-look") null
    home.config.home.packages}}/bin/provable-look";
  gate = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-gate-one") null
    home.config.home.packages}}/bin/provable-gate-one";
  prove = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-prove-tool") null
    home.config.home.packages}}/bin/provable-prove-tool";
  gateAgent = home.config.launchd.agents.provable-gate-one.config;
  proveAgent = home.config.launchd.agents.provable-prove-tool.config;
  gc = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-gc") null
    home.config.home.packages}}/bin/provable-gc";
  taken = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-taken") null
    home.config.home.packages}}/bin/provable-taken";
  interval = agent.config.StartInterval;
  deployWait = deployAgent.waitForNixStore;
  deployArguments = deployAgent.config.ProgramArguments;
  stackAgent = deployAgent.config;
  stackArguments = home.config.launchd.agents.provable-deploy-stack.config.ProgramArguments;
  homeAgent = home.config.launchd.agents.provable-deploy-home.config;
  homeProgram = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-deploy-home") null
    home.config.home.packages}}/bin/provable-deploy-home";
  wants = home.config.home.activation.provableDeploy.data;
  wantsBefore = home.config.home.activation.provableDeploy.before;
  services = home.config.home.activation.provableServices.data;
  stackProgram = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-deploy-stack") null
    home.config.home.packages}}/bin/provable-deploy-stack";
}}"#,
        helpers = helpers.display()
    );
    let json = run_in(
        &helpers,
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "eval",
            "--impure",
            "--json",
            "--expr",
            &expression,
        ],
    );
    let home: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(
        home["generation"]
            .as_str()
            .unwrap()
            .ends_with("-home-manager-generation.drv"),
        "{home}"
    );
    assert_eq!(
        home["programs"],
        serde_json::json!([
            "provable-look",
            "provable-prove-tool",
            "provable-gate-one",
            "provable-gate-three",
            "provable-gate-two",
            "provable-gc",
            "provable-taken",
            "provable-deploy-home",
            "provable-deploy-stack"
        ])
    );
    // A deployment that asks a channel what it wants: each look asks for it, its
    // agent runs while it is pending as any deployment's does, and its program says the
    // channel, the offer (its name) and this machine's system, with a log of its own.
    assert!(
        home["look"]
            .as_str()
            .unwrap()
            .contains("/Users/me/.nix-profile/bin/provable-deploy-home want || true"),
        "{home}"
    );
    assert_eq!(
        home["homeAgent"]["KeepAlive"]["PathState"],
        serde_json::json!({ "/Users/me/.local/state/provable-deploy/home/pending": true })
    );
    let asks = home["homeProgram"].as_str().unwrap();
    assert!(
        asks.contains(&format!(
            "deploy want home --channel https://git.example/me/configuration --target mac --offer home --system \
             {system} --project configuration --from 's3://cache?endpoint=http://cache.example' --command /bin/activate"
        )) && asks.contains("--log /Users/me/Library/Logs/provable-deploy-home.log")
            && asks.contains("--service home")
            && asks.contains("--verify /bin/look-around")
            && asks.contains("--verify-detached") == system.ends_with("-darwin"),
        "{asks}"
    );
    // A repository gated here is one job, whose turn is one command,
    // whole on one line: the checkout, the branch, and each input it takes.
    let gate = home["gate"].as_str().unwrap();
    assert!(
        gate.contains(
            "provable gate --flake /Users/me/one --remote origin --branch main --target main --wait 900 \
             --input dep --channel main --project dep || status=$?"
        ),
        "{gate}"
    );
    assert_eq!(home["gateAgent"]["StartInterval"], 60);
    assert_eq!(home["gateAgent"]["RunAtLoad"], true);
    assert_eq!(
        home["gateAgent"]["StandardOutPath"],
        "/Users/me/Library/Logs/provable-gate-one.log"
    );
    assert!(home["gateAgent"]["WatchPaths"].is_null(), "{home}");
    assert_eq!(
        home["gateAgent"]["ProgramArguments"],
        serde_json::json!(["/Users/me/.nix-profile/bin/provable-gate-one"])
    );
    // It asks for its turn among the machine's jobs before its work, holding its checkout.
    // Proving for a gate elsewhere does too, once it has seen that something is asked for,
    // and says that another machine waits for it, so it goes first.
    let prove = home["prove"].as_str().unwrap();
    assert!(
        gate.contains(
            "machine turn gate-one --holds /Users/me/one --capacity 2 --interval 60 -- \"$0\" --in-turn || status=$?"
        ) && !gate.contains("--asked"),
        "{gate}"
    );
    assert!(
        prove.contains("machine answer tool --url ") && prove.contains(" --capacity 2 --interval "),
        "{prove}"
    );
    // It does nothing the gate did not ask of it: nothing of the repository runs of itself
    // here, and nothing is admitted.
    assert!(
        !prove.contains("prove --due") && !prove.contains("admit --due"),
        "{prove}"
    );
    // The look asks the channels, at their interval, and runs no turn of a gate and proves
    // nothing itself: it has launchd start the agent that proves, by the name launchd has
    // it by, and goes on. Nothing else starts that agent.
    let look = home["look"].as_str().unwrap();
    let label = home["proveAgent"]["Label"].as_str().unwrap();
    assert!(
        look.contains(&format!("-provable-start {label} || true"))
            && !look.contains("bin/provable-prove-")
            && !look.contains("provable-gate-"),
        "{look}"
    );
    assert_eq!(
        home["proveAgent"]["ProgramArguments"],
        serde_json::json!(["/Users/me/.nix-profile/bin/provable-prove-tool"])
    );
    assert!(
        home["proveAgent"]["RunAtLoad"] == false && home["proveAgent"]["StartInterval"].is_null(),
        "{home}"
    );
    assert_eq!(home["interval"], 30);
    assert!(home["gateAgent"]["Sockets"].is_null(), "{home}");
    // Where the repositories it gates are with an input is asked of the checkouts of those
    // that take it, by input; with two inputs taken, one has to be named.
    let taken = home["taken"].as_str().unwrap();
    assert!(
        taken.contains("taken dep /Users/me/one /Users/me/two ;;")
            && taken.contains("taken other /Users/me/three ;;")
            && taken.contains("input=\"${1:-}\"")
            && taken.contains("name an input: dep, other"),
        "{taken}"
    );
    // Told to look, the agent that looks starts: the socket is launchd's, handed
    // to the agent as its standard input, and no agent only waits on it. The program
    // takes the hints that are waiting before it looks.
    let socket = &home["hint"]["Sockets"]["hint"];
    assert_eq!(
        (&socket["SockNodeName"], &socket["SockServiceName"], &socket["SockType"]),
        (&"127.0.0.1".into(), &"7411".into(), &"stream".into())
    );
    assert_eq!(home["hint"]["inetdCompatibility"]["Wait"], true);
    assert_eq!(
        home["agents"],
        serde_json::json!([
            "provable-gate-one",
            "provable-gate-three",
            "provable-gate-two",
            "provable-gc",
            "provable-look",
            "provable-prove-tool"
        ])
    );
    // The collection asks for its turn, then collects the store and the cache as that authority.
    let gc = home["gc"].as_str().unwrap();
    assert!(
        gc.contains("machine turn gc --capacity 2 --interval 3600")
            // The cache is asked with curl, which a background job has no login shell to find.
            && gc.contains("-curl-")
            && gc.contains(
                "machine gc --binary-cache 's3://cache?endpoint=http://cache.example' --cache-authority cache-collect"
            ),
        "{gc}"
    );

    let (drains, asks) = (
        look.find("hint drain").unwrap(),
        look.find("provable-deploy-home want").unwrap(),
    );
    assert!(drains < asks && look.contains("exec < /dev/null"), "{look}");

    assert_eq!(
        home["deployArguments"],
        serde_json::json!(["/Users/me/.nix-profile/bin/provable-deploy-stack", "run", "--agent"])
    );
    assert_eq!(
        home["ProgramArguments"],
        serde_json::json!(["/Users/me/.nix-profile/bin/provable-look"])
    );
    assert_eq!(home["RunAtLoad"], true);
    assert_eq!(home["StandardOutPath"], "/Users/me/Library/Logs/provable-look.log");
    // A deployment of the configuration's own content: wanted by its own commit, from its
    // own checkout, with who may approve what its command holds; and nothing to go back on.
    assert_eq!(
        home["stackArguments"],
        serde_json::json!(["/Users/me/.nix-profile/bin/provable-deploy-stack", "run", "--agent"])
    );
    assert_eq!(
        home["stackAgent"]["KeepAlive"]["PathState"],
        serde_json::json!({ "/Users/me/.local/state/provable-deploy/stack/pending": true })
    );
    // The pause between attempts is the program's own (`--retry-interval`), never launchd's
    // `ThrottleInterval`, which would hold back every start: a new want, and each verify.
    assert!(home["stackAgent"]["ThrottleInterval"].is_null(), "{home}");
    // With a verify command, also every `verifyInterval` seconds, to prove it again.
    assert_eq!(home["stackAgent"]["StartInterval"], 7200);
    assert_eq!(home["stackAgent"]["RunAtLoad"], true);
    assert_eq!(home["wantsBefore"], serde_json::json!(["setupLaunchAgents"]));
    let wants = home["wants"].as_str().unwrap();
    assert!(
        wants.contains("/bin/provable-deploy-stack want") && !wants.contains("provable-deploy-home"),
        "{wants}"
    );
    let stack = home["stackProgram"].as_str().unwrap();
    // It names no commit of its own, which would make every commit a different build: the
    // switch says the commit it was told it switches to.
    let told = "deploy want stack --target main --path /nix/store/x-stack --repository /consumer --command /bin/apply-stack \
         --timeout 3600 --retry-interval 900 --verify /bin/verify-stack \
         --log /Users/me/Library/Logs/provable-deploy-stack.log --approved-by 'mldsa65 AAAA' \
         --approve-authority approver --service stack \
         --commit \"${PROVABLE_DEPLOY_COMMIT:-unknown}\" \"$@\"";
    assert!(stack.contains(told), "{told}: {stack}");
    assert_eq!(home["none"], serde_json::json!({}));
    // The service it replaces is declared to the machine, by the deployment's name; and its
    // property list, when it changed and the service was deployed before, is loaded again
    // by provable's restart, confirmed running.
    let services = home["services"].as_str().unwrap();
    assert!(
        services.contains("provable-service-stack.json")
            && services.contains("provable-service-home.json")
            && services.contains("service restart launchd org.example.home --plist")
            && services.contains("/provable-service\"")
            && services.contains("service restart launchd org.example.stack --plist")
            && services.contains("--running --settle 2")
            && services.contains("--program /Applications/Stack.app/Contents/MacOS/Stack"),
        "{services}"
    );
    let stack = home["stackProgram"].as_str().unwrap();
    assert!(
        // provable checks an approval's signature itself: the program brings no tool for it.
        stack.contains("no channel to go back on")
            && !stack.contains("openssl")
            && stack.contains("approve | bless | confirm | revoke"),
        "{stack}"
    );
    assert!(home["watches"].is_null(), "{home}");
    if cfg!(target_os = "macos") {
        assert_eq!(home["enabled"], true, "{home}");
        // Started through a launcher named after the agent, the deploy agent too.
        assert_eq!(home["waitForNixStore"], false, "{home}");
        assert_eq!(home["deployWait"], false, "{home}");
    }
}

/// Real Nix: a machine declares a project once, its parts in whichever modules they belong,
/// and everything that follows it has them; a command typed by hand is told the same as the
/// machine's jobs, in the file it reads. An entry that names a project the machine does not
/// declare, and a deployment that does not have one source, is refused with what is wrong.
#[test]
fn real_nix_a_machine_declares_each_project_once_for_everything_that_follows_it() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let evaluated = |modules: &str| -> Result<serde_json::Value, String> {
        let expression = format!(
            r#"let
  pkgs = import {nixpkgs} {{ system = "x86_64-linux"; }};
  inherit (pkgs) lib;
  options.options.provable = import {helpers}/machine_options.nix {{ inherit lib; }};
  base = {{ provable.package = pkgs.hello; provable.flake.path = "/configuration"; }};
  cfg = (lib.evalModules {{ modules = [ options base ] ++ {modules}; }}).config.provable;
  machine = import {helpers}/machine.nix {{ inherit lib pkgs cfg; }};
  texts = lib.mapAttrs (_: program: program.text);
in {{
  inherit (machine) file says looks works collects;
  deploy = texts machine.deployPrograms;
  prove = texts machine.provePrograms;
  gate = texts machine.gatePrograms;
}}"#,
            helpers = helpers.display()
        );
        let output = nix_in(&helpers, &["eval", "--impure", "--json", "--expr", &expression]);
        match output.status.success() {
            true => Ok(serde_json::from_slice(&output.stdout).unwrap()),
            false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
        }
    };
    let declared = evaluated(
        r#"[
          { provable.projects.app.url = "ssh://git@host/owner/app"; }
          { provable.projects.app.signedBy = [ "ssh-ed25519 AAAA" ]; }
          { provable.projects.app.signedBy = [ "mldsa65 BBBB" ]; }
          { provable.projects.tool = { url = "https://host/owner/tool"; signedBy = [ "ssh-ed25519 CCCC" "mldsa65 DDDD" ]; }; }
          { provable.binaryCache.url = "https://cache.example"; }
          { provable.binaryCache.readAuthority = "cache-read"; }
          { provable.routes = "/routes.json"; provable.hint.tell = [ "builder:7377" ]; }
          { provable.deploy.app = { project = "app"; command = "/bin/install"; }; }
          { provable.deploy.app = { offer = "application"; verify = "/bin/look"; }; }
          { provable.prove.app = { }; provable.prove.other = { project = "tool"; target = "release"; }; }
          { provable.gate.tool = { path = "/tool"; inputs.app = { }; }; }
          { provable.gate.unnamed = { path = "/unnamed"; inputs.library.project = "app"; }; }
        ]"#,
    )
    .unwrap();
    let text = |kind: &str, name: &str| declared[kind][name].as_str().unwrap().to_owned();
    let app = "--project app --signed-by 'ssh-ed25519 AAAA' --signed-by 'mldsa65 BBBB'";
    for (program, told) in [
        (
            text("deploy", "app"),
            "--channel ssh://git@host/owner/app --target main --offer application",
        ),
        (text("deploy", "app"), app),
        (
            text("deploy", "app"),
            "--from https://cache.example --cache-authority cache-read",
        ),
        (text("deploy", "app"), "--verify /bin/look --routes /routes.json"),
        (
            text("prove", "app"),
            "answer app --url ssh://git@host/owner/app --project app --target main",
        ),
        (
            text("prove", "other"),
            "answer other --url https://host/owner/tool --project tool --target release",
        ),
        (text("prove", "other"), "PROVABLE_BINARY_CACHE=https://cache.example"),
        (text("gate", "tool"), "PROVABLE_BINARY_CACHE=https://cache.example"),
        (text("gate", "tool"), &format!("--input app --channel main {app}")),
        (
            text("gate", "unnamed"),
            &format!("--input library --channel main {app}"),
        ),
    ] {
        assert!(program.contains(told), "{told}: {program}");
    }

    // A repository gated here follows what it takes, by the SSH keys of the project it is.
    let here = tempfile::tempdir().unwrap();
    let file = here.path().join("machine.json");
    fs::write(&file, declared["file"].as_str().unwrap()).unwrap();
    let taker = |repository: &str, signed_by: &[&str]| crate::machine::Taker {
        of: "ssh://git@host/owner/app".into(),
        repository: repository.into(),
        signed_by: signed_by.iter().map(|key| (*key).to_owned()).collect(),
    };
    assert_eq!(
        crate::machine::read(&file).unwrap(),
        crate::machine::Machine {
            binary_cache: Some("https://cache.example".into()),
            authorities: Some("/routes.json".into()),
            hints: vec!["builder:7377".into()],
            takers: vec![taker("/tool", &["ssh-ed25519 CCCC"]), taker("/unnamed", &[])],
        }
    );
    // It collects the cache only where it says as whom; and with nothing declared it has no
    // job and no file.
    assert_eq!(declared["collects"], false);
    let none = evaluated("[ ]").unwrap();
    for what in ["says", "looks", "works", "collects"] {
        assert_eq!(none[what], false, "{what}");
    }

    for (module, why) in [
        (
            r#"deploy.app = { project = "app"; command = "/bin/install"; }; projects.tool = { url = "/t"; signedBy = [ ]; }"#,
            "provable.deploy.app names the project app, which provable.projects does not declare; it declares: tool",
        ),
        ("prove.app = { }", "provable.prove.app names the project app"),
        (
            r#"gate.tool = { path = "/tool"; inputs.app = { }; }"#,
            "provable.gate.tool.inputs.app names the project app",
        ),
        (
            r#"gate.tool = { path = "/tool"; project = "tool"; inputs.app = { }; }; projects.app = { url = "/app"; signedBy = [ ]; }"#,
            "provable.gate.tool names the project tool",
        ),
        (
            r#"deploy.app = { command = "/bin/install"; }"#,
            "provable.deploy.app says neither",
        ),
        (
            r#"deploy.app = { command = "/bin/install"; project = "app"; path = "/x"; }"#,
            "provable.deploy.app says both a project and a path",
        ),
        (
            r#"deploy.app = { command = "/bin/install"; offer = "app"; path = "/x"; }"#,
            "provable.deploy.app says an offer and a path",
        ),
        (
            r#"deploy.app = { command = "/bin/install"; project = "app"; commit = "abc"; }"#,
            "provable.deploy.app says a commit and a project",
        ),
        (
            r#"projects.app.url = "/app"; prove.app = { }"#,
            "provable.projects.app.signedBy",
        ),
        (
            r#"projects.app = { url = "/app"; signedBy = [ ]; }; prove.app = { }"#,
            "provable.projects.app.signedBy names no SSH key",
        ),
    ] {
        let said = evaluated(&format!("[ {{ provable = {{ {module}; }}; }} ]")).unwrap_err();
        assert!(said.contains(why), "{module}: {said}");
    }
}
