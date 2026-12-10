#!/usr/bin/env python3
"""Chooses the profile, certificate and team the iPhone runner is signed with.

Reads the installed development provisioning profiles and the keychain's valid
code-signing identities, and keeps the viable (profile, certificate) pairs: an
unexpired development profile whose App ID allows dev.mobipilot.runner (exact,
TEAM.* or *), holding a certificate that the keychain lists as valid, and, with
a device, listing that device. It never writes to the keychain or the profiles.

  signing.py [--list] [--device UDID]

  default  prints one tab-separated line on stdout: team, certificate SHA-1,
           profile path, profile name, certificate name. Exit 0 when exactly one
           team is viable (or MOBIPILOT_IOS_TEAM picks one), 2 when several
           teams are viable (they are listed on stderr, nothing is guessed),
           3 when none is (the reasons and the one-time manual step are on
           stderr).
  --list   prints the viable candidates and what was skipped on stdout, exit 0.

Environment: MOBIPILOT_IOS_TEAM, MOBIPILOT_IOS_PROFILE (profile name),
MOBIPILOT_IOS_IDENTITY (a SHA-1 or part of the certificate name) narrow the
choice; MOBIPILOT_IOS_DEVICE is --device's default. For tests,
MOBIPILOT_SIGNING_PROFILES (a directory of profiles, plain plists accepted),
MOBIPILOT_SIGNING_IDENTITIES (a file holding `security find-identity -v -p
codesigning` output) and MOBIPILOT_SIGNING_NOW (an ISO time) replace the host's.

The Rust side (crates/ios/src/signing.rs, read by `mobipilot doctor`) applies the
same rules; keep the two in step.
"""
import datetime
import hashlib
import os
import plistlib
import re
import subprocess
import sys

RUNNER = "dev.mobipilot.runner"
DIRS = [
    "~/Library/Developer/Xcode/UserData/Provisioning Profiles",
    "~/Library/MobileDevice/Provisioning Profiles",
]
MANUAL = f"""no viable provisioning profile. A free or personal team has no profile for {RUNNER} until Xcode makes one, which no script can do. One time, in Xcode:
  1. Settings > Accounts: sign in with the team's Apple ID and let Xcode create the Apple Development certificate (Manage Certificates).
  2. File > New > Project > iOS App, team = that team, Bundle Identifier = {RUNNER}.
  3. Select the phone as the run destination and press Run once (the phone must be unlocked, trusted and in Developer Mode).
This creates "iOS Team Provisioning Profile: {RUNNER}". A wildcard profile ("iOS Team Provisioning Profile: *") also works. Then run this again."""


def identities():
    path = os.environ.get("MOBIPILOT_SIGNING_IDENTITIES")
    if path:
        text = open(path).read()
    else:
        text = subprocess.run(["security", "find-identity", "-v", "-p", "codesigning"],
                              capture_output=True, text=True).stdout
    found = {}
    for m in re.finditer(r'^\s*\d+\) ([0-9A-Fa-f]{40}) "(.*)"', text, re.M):
        found[m.group(1).upper()] = m.group(2)
    return found


def read_profile(path):
    data = open(path, "rb").read()
    if not data.lstrip().startswith((b"<?xml", b"<plist", b"bplist")):
        r = subprocess.run(["security", "cms", "-D", "-i", path], capture_output=True)
        if r.returncode:
            return None
        data = r.stdout
    try:
        return plistlib.loads(data)
    except Exception:
        return None


def profile_files():
    override = os.environ.get("MOBIPILOT_SIGNING_PROFILES")
    dirs = [override] if override else [os.path.expanduser(d) for d in DIRS]
    return sorted(os.path.join(d, f) for d in dirs if os.path.isdir(d)
                  for f in os.listdir(d) if f.endswith((".mobileprovision", ".plist")))


def allows(app_id, team):
    pattern = app_id[len(team) + 1:] if app_id.startswith(team + ".") else app_id
    return pattern == RUNNER or pattern == "*" or (pattern.endswith("*") and RUNNER.startswith(pattern[:-1]))


def now():
    text = os.environ.get("MOBIPILOT_SIGNING_NOW")
    if text:
        return datetime.datetime.fromisoformat(text.replace("Z", ""))
    return datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)


def analyse(device):
    keys = identities()
    viable, skipped = [], []
    for path in profile_files():
        p = read_profile(path)
        if not isinstance(p, dict):
            continue
        name = p.get("Name", os.path.basename(path))
        team = (p.get("TeamIdentifier") or [""])[0]
        ent = p.get("Entitlements", {})
        app_id = ent.get("application-identifier", "")
        expires = p.get("ExpirationDate")
        reason = None
        if not team or not ent.get("get-task-allow"):
            reason = "not a development profile"
        elif expires is None or expires.replace(tzinfo=None) <= now():
            reason = "expired"
        elif not allows(app_id, team):
            reason = f"its App ID does not allow {RUNNER}"
        hashes = [h for h in (hashlib.sha1(c).hexdigest().upper() for c in p.get("DeveloperCertificates", [])) if h in keys]
        if reason is None and not hashes:
            reason = "none of its certificates is a valid identity in the keychain"
        if reason is None and device and device not in p.get("ProvisionedDevices", []):
            reason = f"it does not list the device {device}"
        if reason:
            skipped.append((name, team, reason))
            continue
        pattern = app_id[len(team) + 1:]
        viable.append({"team": team, "profile": name, "path": path, "hashes": hashes, "keys": keys,
                       "expires": expires.strftime("%Y-%m-%d"), "app": pattern,
                       "exact": pattern == RUNNER, "date": expires})
    return viable, skipped


def line(c, device, hash_=None):
    h = hash_ or c["hashes"][0]
    checked = "device listed" if device else "device not checked"
    return (f"team {c['team']}  certificate {c['keys'][h]!r} ({h[:8]})  profile {c['profile']!r}  "
            f"expires {c['expires']}  App ID {c['app']}  {checked}")


def narrow(viable):
    team = os.environ.get("MOBIPILOT_IOS_TEAM", "").strip()
    prof = os.environ.get("MOBIPILOT_IOS_PROFILE", "").strip()
    ident = os.environ.get("MOBIPILOT_IOS_IDENTITY", "").strip()
    out = []
    for c in viable:
        if team and c["team"].upper() != team.upper():
            continue
        if prof and c["profile"] != prof:
            continue
        if ident:
            hs = [h for h in c["hashes"] if h == ident.upper() or ident in c["keys"][h]]
            if not hs:
                continue
            c = dict(c, hashes=hs)
        out.append(c)
    return out


def main(argv):
    device = os.environ.get("MOBIPILOT_IOS_DEVICE", "")
    if "--device" in argv:
        device = argv[argv.index("--device") + 1]
    viable, skipped = analyse(device)
    if "--list" in argv:
        for c in viable:
            print(line(c, device))
        for name, team, why in skipped:
            print(f"skipped profile {name!r} (team {team}): {why}")
        return 0
    err = lambda text: print(text, file=sys.stderr)  # noqa: E731
    chosen = narrow(viable)
    if viable and not chosen:
        err("build.sh: no viable candidate matches MOBIPILOT_IOS_TEAM / MOBIPILOT_IOS_PROFILE / MOBIPILOT_IOS_IDENTITY. Viable:")
        for c in viable:
            err("  " + line(c, device))
        return 3
    if not chosen:
        err("build.sh: " + MANUAL)
        for name, team, why in skipped:
            err(f"  skipped profile {name!r} (team {team}): {why}")
        return 3
    teams = sorted({c["team"] for c in chosen})
    if len(teams) > 1:
        err(f"build.sh: {len(teams)} signing teams are viable; refusing to guess. Set MOBIPILOT_IOS_TEAM to one of {', '.join(teams)} (and optionally MOBIPILOT_IOS_PROFILE, MOBIPILOT_IOS_IDENTITY):")
        for c in chosen:
            err("  " + line(c, device))
        return 2
    # One team: an exact App ID beats a wildcard, then the later expiry wins.
    best = sorted(chosen, key=lambda c: (not c["exact"], -c["date"].timestamp()))[0]
    h = best["hashes"][0]
    err("build.sh: signing with " + line(best, device, h))
    print("\t".join([best["team"], h, best["path"], best["profile"], best["keys"][h]]))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
