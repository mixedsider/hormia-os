"""Check only synthetic Proposal wire and shape examples, without network I/O."""

import json
from pathlib import Path
import sys

from jsonschema import Draft202012Validator


HERE = Path(__file__).resolve().parent
MAX_BYTES = 4096


def parse_integer(token):
    if token == "-0":
        raise ValueError("negative zero JSON notation")
    return int(token)


def reject_number(_):
    raise ValueError("expected integer JSON notation")


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate object member")
        result[key] = value
    return result


def check_wire(raw, validator):
    if len(raw) > MAX_BYTES:
        return {"wire"}
    try:
        value = json.loads(raw.decode("utf-8"), parse_int=parse_integer,
                           parse_float=reject_number, parse_constant=reject_number,
                           object_pairs_hook=unique_object)
    except (ValueError, RecursionError):
        return {"wire"}
    return {error.validator for error in validator.iter_errors(value)}


def main():
    schema_path = Path(sys.argv[1]) if len(sys.argv) == 2 else HERE / "proposal.v1.schema.json"
    schema = json.loads(schema_path.read_text(encoding="utf-8"))
    Draft202012Validator.check_schema(schema)
    validator = Draft202012Validator(schema)
    examples = json.loads((HERE / "examples.v1.json").read_text(encoding="utf-8"))
    cases = []
    for example in examples:
        value = example["raw"] if "raw" in example else json.dumps(example["value"])
        expected = example["expected"]
        if expected == "VALID_SHAPE":
            keyword = None
        elif expected == "INVALID":
            keyword = example["keyword"]
        else:
            raise ValueError("unknown fixture verdict")
        cases.append((example["id"], keyword, value.encode("utf-8")))

    observed = {"kind": "observe", "candidate_id": 22, "observation_ids": [103]}
    basic = json.dumps(observed).encode()
    cases.extend([
        ("wire-size-limit", None, basic.ljust(MAX_BYTES, b" ")),
        ("wire-size-overflow", "wire", basic.ljust(MAX_BYTES + 1, b" ")),
        ("invalid-utf8", "wire", basic + b"\xff"),
        ("observation-count-limit", None,
         json.dumps(dict(observed, observation_ids=list(range(64)))).encode()),
        ("observation-count-overflow", "maxItems",
         json.dumps(dict(observed, observation_ids=list(range(65)))).encode()),
    ])
    if len({case[0] for case in cases}) != len(cases):
        raise ValueError("duplicate fixture ID")
    failures = []
    for case_id, keyword, wire in cases:
        actual = check_wire(wire, validator)
        if (keyword is None and actual) or (keyword is not None and keyword not in actual):
            failures.append(case_id)
    if failures:
        print("FAIL:", ", ".join(failures))
        return 1
    print(f"PASS: {len(cases)} synthetic wire and shape cases")
    return 0


if __name__ == "__main__":
    sys.exit(main())
