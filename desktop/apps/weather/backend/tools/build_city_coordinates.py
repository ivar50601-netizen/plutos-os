#!/usr/bin/env python3
"""Write data/city_coordinates.tsv: where each city of apps-core's cities.tsv is, from GeoNames (CC BY 4.0)."""
import hashlib
import io
import sys
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve()
DATA = HERE.parents[1] / "data"
CORE = HERE.parents[4] / "apps-core"
sys.path.insert(0, str(CORE / "tools"))
from build_cities import fetch  # noqa: E402


def rounded(degrees):
    """Two decimals are about a kilometre: the city, and no address in it."""
    return f"{round(float(degrees), 2) + 0:.2f}"


def main():
    places = {}
    text = zipfile.ZipFile(io.BytesIO(fetch("cities15000.zip"))).read("cities15000.txt")
    for line in text.decode("utf-8").splitlines():
        p = line.split("\t")
        places[p[0]] = f"{p[0]}\t{rounded(p[4])}\t{rounded(p[5])}\n"
    cities = (CORE / "data/cities.tsv").read_text(encoding="utf-8").splitlines()
    numbers = [line.split("\t")[0] for line in cities]
    missing = [n for n in numbers if n not in places]
    if missing:
        sys.exit(f"GeoNames doesn't say where these are: {', '.join(missing)}")
    data = "".join(places[n] for n in numbers).encode("utf-8")
    (DATA / "city_coordinates.tsv").write_bytes(data)
    print(f"{len(numbers)} cities, {len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()}")


if __name__ == "__main__":
    main()
