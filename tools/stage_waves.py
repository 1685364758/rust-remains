"""Probation.createWave reads ordered units, with an optional next-wave timer."""


def stage(trial, room, name, write_table):
    waves = trial.findall("wave")
    if not waves:
        raise ValueError(f"missing waves in {name}")
    if not room.findall("obj[@id='enspawn']"):
        raise ValueError(f"missing wave spawn points in {name}")

    def rows():
        for index, wave in enumerate(waves):
            if not len(wave) or wave.attrib.keys() - {"t"}:
                raise ValueError(f"invalid wave {index} in {name}")
            for unit in wave:
                if unit.tag != "obj" or len(unit) or unit.attrib.keys() - {"id", "tr", "hero"}:
                    raise ValueError(f"unsupported wave unit {unit.attrib} in {name}")
                # Unqualified families roll on arrival. An explicit tr, including
                # zero, binds the corresponding authored encounter prototype.
                key = unit.attrib["id"] + unit.get("tr", "")
                key = {"landturret": "turret1", "robot": "robobrain",
                       "hellhound": "hellhound1"}.get(key, key)
                yield index, wave.get("t", ""), key, unit.get("hero", 0)

    write_table(f"{name}/waves.csv", "wave seconds id hero", rows())
