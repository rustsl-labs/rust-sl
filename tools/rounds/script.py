"""Console commands for golden_round: the scenario of tools/bench for the dummies, and events around it.

    python3 script.py <clients> <dummies> <frames> <god mode, 0 or 1> > script.txt"""
import pathlib
import sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "bench"))
import bench
clients, dummies, frames, god = map(int, sys.argv[1:5])
ROLES = [1, 6, 15, 1, 11, 18, 5, 1, 16, 6]
out = []
say = lambda frame, command: out.append((frame, command))
say(10, "forcestart"); say(20, "/roundlock enable")
for i in range(dummies):
    say(30 + i, f"/dummy spawn Bot{i}")
def classes(frame):
    roles = {}
    for i in range(clients):
        roles.setdefault(ROLES[i % 10], []).append(i + 2)
    for role, ids in roles.items():
        say(frame, f"/forceclass {bench.ids(ids)} {role}")
start = 40 + dummies
classes(start)
scenario = bench.Scenario(dummies)
scenario.roles = {k + clients: v for k, v in scenario.roles.items()}
scenario.all = list(scenario.roles)
for role in dict.fromkeys(scenario.roles.values()):
    say(start + 5, f"/forceclass {bench.ids(scenario.of(role))} {role}")
everyone = bench.ids(range(2, clients + dummies + 2))
if god:
    say(start + 10, f"/god {everyone} enable")
for c in scenario.equip():
    say(start + 60, c)
say(200, "/open **")
walkers = bench.ids(range(2, clients + 2))
if clients:
    say(400, f"/noclip {walkers} enable"); say(560, f"/noclip {walkers} disable")
for n, frame in enumerate(range(700, frames, 12)):
    if dummies:
        for c in scenario.step(n):
            say(frame, c)
if not god:
    for frame in range(1900, frames, 1200):
        classes(frame)
    events = ["/cassie pitch_0.5 attention all personnel", "/lockdown", "/close **", "/open **", "/effect Blinded 1 5 2.3.4.", "/give 2.3.4.5. 20.14.25.",
              "/wave spawn NtfWave", "/elevator send *", "/overcharge 5", "/drop 2.3.", "/hp 5. 50", "/bc 3 hello", "/914 use", "/cleanup items", "/tesla", "/wave spawn ChaosWave",
              "/nuke on", "/nuke start", "/nuke stop", "/scale 6. 1.1 1.1 1.1", "/decontamination force", "/open **"]
    for i, e in enumerate(events):
        say(800 + i * 150, e)
out.sort(key=lambda c: c[0])
for frame, command in out:
    if frame <= frames:
        print(frame, command)
