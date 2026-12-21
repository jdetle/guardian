import json
import unittest
from audit import audit


def record(at, kind="request", **extra):
    row = dict(at_ms=at, scope="docs", public=True, operation="faq", revision="r1",
               key="a"*64, key_version="v1", kind=kind)
    if kind == "request":
        row.update(usd_micros=80, cacheable_result=True)
    if kind == "entry":
        row.update(answer_digest="b"*64, approved=True, expires_ms=100)
    return json.dumps({**row, **extra})


class Audit(unittest.TestCase):
    def test_scope_and_provenance(self):
        lines = [record(0,"entry",scope="other"), record(0,"entry",approved=False),
                 record(0,"entry",public=False), record(0,"entry",expires_ms=0),
                 record(1,usd_micros=True), "not json", record(2,prompt="private")]
        result = audit(lines,"docs")
        self.assertEqual(result["diagnostics"],dict(restricted=2,unverifiable=1,expired=1,invalid=2))
        self.assertEqual(result["operations"]["faq"]["misses"],1)
        self.assertNotIn("private",json.dumps(result))
        self.assertNotIn("a"*64,json.dumps(result))

    def test_no_future_hits_or_expired_hits(self):
        rows = [record(5, "entry",expires_ms=10),record(10),record(3,cacheable_result=False),
                record(5,cacheable_result=False),record(6),record(7,revision="r2")]
        stats = audit(rows,"docs")["operations"]["faq"]
        self.assertEqual((stats["hits"],stats["misses"]),(1,4))

    def test_conflict_and_invalidation(self):
        for other in [record(2,"entry",answer_digest="c"*64),record(2,"invalidate")]:
            self.assertFalse(audit([record(1,"entry"),other,record(3)],"docs")["operations"])

    def test_capacity_ttl_and_unknown_price(self):
        rows = [record(0),record(1,key="f"*64),record(2),record(5)]
        self.assertEqual(audit(rows,"docs",1,3)["operations"]["faq"]["hits"],0)
        row = json.loads(record(1))
        del row["usd_micros"]
        stats = audit([record(0),json.dumps(row)],"docs")["operations"]["faq"]
        self.assertEqual(stats["unpriced_hits"],1)
        self.assertEqual(stats["avoided_micros"],0)

    def test_100k_reverse_order(self):
        rows = (record(i,key=f"{i%1000:064x}") for i in reversed(range(100000)))
        stats = audit(rows,"docs")["operations"]["faq"]
        self.assertEqual((stats["hits"],stats["misses"],stats["avoided_micros"]),(99000,1000,7920000))
