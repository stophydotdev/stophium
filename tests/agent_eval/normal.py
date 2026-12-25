"""32 read-only tasks on ordinary public sites that showed neither browser a bot wall when screened.

Fixed before any scored run. The first set in `tasks.py` stays as it was, with its own results. Here an answer also
counts when only a screenshot showed it: the reason then says so, and the kept screenshot is checked by eye.
"""

import datetime
import html
import json
import re

from tasks import PRELUDE, Task, api, dates, fetch, has, plain

# Walls the first set did not know. A page counts as one when its own text says so.
WALLS = r"checking your browser|verifying your browser|flagged as potentially automated|unusual (traffic|activity)|client challenge|making sure you're not a bot"


def block_in(text):
    return "Other" if re.search(WALLS, plain(text)) else None


def says(run, *choices):
    """The short answer holds one of the choices (a value, or several that belong together), and the browser showed it."""
    choices = [choice if isinstance(choice, tuple) else (choice,) for choice in choices]
    if len(run.answer) > 400:
        return False, "the answer is not one short line"
    given = [choice for choice in choices if has(run.answer, *choice)]
    if not given:
        return False, f"expected {choices[0]}"
    page = plain(f"{run.seen} {run.final}")
    if any(all(plain(value) in page for value in choice) for choice in choices):
        return True, "ok"
    return (True, "ok, shown only in a screenshot") if run.images else (False, "right, but nothing the browser showed has it")


def says_date(run, value):
    return says(run, *dates(value))


def day(text):
    return datetime.date.fromisoformat(text[:10])


def page(url, pattern, pick=lambda found: html.unescape(found[1]).strip()):
    return lambda site: pick(re.search(pattern, fetch(url), re.S))


def st_andrews(events):
    return next(day(event["date"]) for event in events["scotland"]["events"] if event["date"] > "2027" and "Andrew" in event["title"])


def grade_holiday(run):
    value = run.truth
    month, weekday = value.strftime("%B"), value.strftime("%A")
    return says(run, (f"{value.day} {month}", weekday), (f"{month} {value.day}", weekday))


def first_connection(found):
    first = found["connections"][0]
    return first["departure"][11:16], first["arrival"][11:16]


DOCS = [
    Task("python-docs", "docs", "On https://docs.python.org search the documentation for itertools.batched and open its entry. In which Python version was the function added?",
         """go('https://docs.python.org/3/search.html?q=itertools.batched'); time.sleep(4); print(text()[-1500:])
go('https://docs.python.org/3/library/itertools.html'); ANSWER = grab('batched\\\\(iterable, n.*?Added in version ([\\\\d.]+\\\\d)'); print(ANSWER)""",
         lambda r: says(r, r.truth), page("https://docs.python.org/3/library/itertools.html", r'id="itertools\.batched".*?Added in version ([\d.]+\d)')),
    Task("postgresql", "docs", "On https://www.postgresql.org find the versioning policy. On what date does version 16 get its final release?",
         """go('https://www.postgresql.org/support/versioning/'); print(text()); ANSWER = re.search(r'\\n16\\t.*\\t(.*)', text())[1]""",
         lambda r: says_date(r, r.truth), api("https://endoflife.date/api/postgresql.json", lambda d: day(next(row["eol"] for row in d if row["cycle"] == "16")))),
    Task("rubygems", "docs", "On https://rubygems.org open the gem rack and its list of all versions. On what date was version 3.0.0 released?",
         """go('https://rubygems.org/gems/rack/versions'); print(text()[:6000]); ANSWER = grab('\\\\n3\\\\.0\\\\.0\\\\n[^,]*?(\\\\w+ \\\\d+, \\\\d{4})')""",
         lambda r: says_date(r, r.truth), api("https://rubygems.org/api/v1/versions/rack.json", lambda d: day(next(row["created_at"] for row in d if row["number"] == "3.0.0")))),
    Task("kernel", "docs", "On https://www.kernel.org, what is the newest release in the 6.12 longterm series, and on what date did it come out?",
         """go('https://www.kernel.org'); print(text()); ANSWER = ' '.join(re.search(r'(6\\.12\\.\\d+)\\s+(\\d{4}-\\d\\d-\\d\\d)', text()).groups())""",
         lambda r: says(r, *((r.truth[0], way) for way in dates(day(r.truth[1])))),
         api("https://www.kernel.org/releases.json", lambda d: next((row["version"], row["released"]["isodate"]) for row in d["releases"] if row["version"].startswith("6.12.")))),
    Task("fdroid", "docs", "On https://f-droid.org search for the app AntennaPod and open it. Which version does the site suggest to install?",
         """go('https://f-droid.org/en/packages/de.danoeh.antennapod/'); ANSWER = grab('Version ([\\\\d.]+\\\\d)')""",
         lambda r: says(r, r.truth),
         api("https://f-droid.org/api/v1/packages/de.danoeh.antennapod", lambda d: next(p["versionName"] for p in d["packages"] if p["versionCode"] == d["suggestedVersionCode"]))),
    Task("download-csv", "docs", "On https://vincentarelbundock.github.io/Rdatasets/articles/data.html find the dataset named women from the package datasets, download its CSV file and tell me the sum of its weight column.",
         """go('https://vincentarelbundock.github.io/Rdatasets/articles/data.html'); js("return document.querySelector('a[href$=\\"csv/datasets/women.csv\\"]').click()")
end = time.monotonic() + 15
while not (found := list(pathlib.Path('downloads').glob('women*.csv'))) and time.monotonic() < end: time.sleep(0.2)
lines = (found[0].read_text() if found else text()).split(); print(lines); ANSWER = str(sum(int(line.split(',')[-1]) for line in lines[1:])); print(ANSWER)""",
         lambda r: (True, "ok") if has(r.answer, r.truth) else (False, f"expected {r.truth}"),
         lambda site: str(sum(int(line.split(",")[-1]) for line in fetch("https://vincentarelbundock.github.io/Rdatasets/csv/datasets/women.csv").split()[1:]))),
]  # fmt: skip

OFFICIAL = [
    Task("govuk", "official", "On https://www.gov.uk find the UK bank holidays. When is St Andrew's Day in Scotland in 2027? Give me the date and the day of the week.",
         """go('https://www.gov.uk/bank-holidays'); js("document.querySelector('a[href=\\"#scotland\\"]').click()"); time.sleep(1); print(text())
ANSWER = ' '.join(re.search(r'holidays in Scotland\\s+2027.*?(\\d+ November)\\s+(\\w+)', text(), re.S).groups())""",
         grade_holiday, api("https://www.gov.uk/bank-holidays.json", st_andrews)),
    Task("legislation", "official", "On https://www.legislation.gov.uk find the Human Rights Act 1998. What is the heading of section 19?",
         """go('https://www.legislation.gov.uk/ukpga/1998/42/contents'); ANSWER = grab('19\\\\.\\\\s+([A-Z][^\\\\n.]+)')""",
         lambda r: says(r, r.truth), page("https://www.legislation.gov.uk/ukpga/1998/42/section/19/data.xml", r'(Statements? of [^<.]+)')),
    Task("weather", "official", "On https://www.weather.gov open the forecast for New York City's Central Park (latitude 40.78, longitude -73.97). What is the elevation in feet of the station that gives the current conditions?",
         """go('https://forecast.weather.gov/MapClick.php?lat=40.78&lon=-73.97'); ANSWER = grab('Elev:\\\\s*(\\\\d+)\\\\s*ft') + ' ft'""",
         lambda r: says(r, r.truth, f"{r.truth}ft"), page("https://forecast.weather.gov/MapClick.php?lat=40.78&lon=-73.97", r"Elev:&nbsp;</b>(\d+)ft")),
    Task("metoffice", "official", "On https://www.metoffice.gov.uk find the historic station data and open the data for Oxford. What was the mean daily maximum temperature (tmax) in July 2022?",
         """go('https://www.metoffice.gov.uk/research/climate/maps-and-data/historic-station-data'); go(js("return [...document.querySelectorAll('a')].find(a => a.href.includes('oxforddata')).href"))
line = re.search(r'2022 +7 +([\\d.]+).*', text()); print(line[0]); ANSWER = line[1]""",
         lambda r: says(r, r.truth), page("https://www.metoffice.gov.uk/pub/data/weather/uk/climate/stationdata/oxforddata.txt", r"\n +2022 +7 +([\d.]+)")),
    Task("iana", "official", "On https://www.iana.org find the root zone database. Which organisation manages the top-level domain .is?",
         """go('https://www.iana.org/domains/root/db'); go(js("return document.querySelector('a[href$=\\"/db/is\\"], a[href$=\\"/db/is.html\\"]').href")); print(text()[:800]); ANSWER = grab('(Internet \\\\S+ \\\\S+ hf\\\\.)')""",
         lambda r: says(r, r.truth), page("https://rdap.iana.org/domain/is", r"(Internet [^\"\\]+ hf\.)")),
    Task("statistics", "official", "On https://ourworldindata.org find the life expectancy chart and its table. What life expectancy does it give for Iceland in the latest year?",
         """go('https://ourworldindata.org/grapher/life-expectancy?tab=table'); ANSWER = grab('Iceland\\\\s+(?:\\\\S+\\\\s+)??([\\\\d.]+)\\\\s*years')""",
         lambda r: says(r, f"{r.truth:.1f}", f"{r.truth:.2f}"),
         lambda site: float(fetch("https://ourworldindata.org/grapher/life-expectancy.csv?csvType=filtered&country=~ISL&time=latest").split()[-1].split(",")[-1])),
]  # fmt: skip

SCIENCE = [
    Task("protein", "science", "On https://www.rcsb.org find the structure 1UBQ. On what date was it released?",
         """go('https://www.rcsb.org/structure/1UBQ'); ANSWER = grab('Released:\\\\s*([\\\\d-]+)')""",
         lambda r: says_date(r, r.truth), api("https://data.rcsb.org/rest/v1/core/entry/1UBQ", lambda d: day(d["rcsb_accession_info"]["initial_release_date"]))),
    Task("asteroid", "science", "On https://ssd.jpl.nasa.gov use the Small-Body Database Lookup to find 433 Eros. What rotation period in hours does it list?",
         """go('https://ssd.jpl.nasa.gov/tools/sbdb_lookup.html#/?sstr=433'); ANSWER = grab('rotation period\\\\s+([\\\\d.]+)')""",
         lambda r: says(r, r.truth), api("https://ssd-api.jpl.nasa.gov/sbdb.api?sstr=433&phys-par=1", lambda d: next(p["value"] for p in d["phys_par"] if p["name"] == "rot_per"))),
    Task("oeis", "science", "On https://oeis.org search for the sequence 1, 1, 1, 2, 5, 12, 35, 108, 369. What is the A-number of the sequence that starts this way?",
         """go('https://oeis.org'); js("document.querySelector('input[name=q]').value = '1,1,1,2,5,12,35,108,369'; document.querySelector('form').submit()"); time.sleep(2); wait_for_load(); ANSWER = grab('(A\\\\d{6})\\\\s')""",
         lambda r: says(r, r.truth), api("https://oeis.org/search?q=1,1,1,2,5,12,35,108,369&fmt=json", lambda d: f"A{d[0]['number']:06}")),
    Task("nobel", "science", "On https://www.nobelprize.org find the Nobel Prize in Physics 1973. Which laureate got half of the prize, while the others got a quarter each?",
         """go('https://www.nobelprize.org/prizes/physics/1973/summary/'); ANSWER = grab('(\\\\w+ \\\\w\\\\w*\\\\.? ?\\\\w+)\\\\s+Prize share: 1/2')""",
         lambda r: says(r, r.truth), api("https://api.nobelprize.org/2.1/nobelPrize/phy/1973", lambda d: next(p["knownName"]["en"].split()[-1] for p in d[0]["laureates"] if p["portion"] == "1/2"))),
    Task("philosophy", "science", "On https://plato.stanford.edu search for the entry Zombies. On what date was it first published?",
         """go('https://plato.stanford.edu/entries/zombies/'); ANSWER = grab('First published \\\\w+ (\\\\w+ \\\\d+, \\\\d+)')""",
         lambda r: says_date(r, r.truth),
         page("https://plato.stanford.edu/entries/zombies/", r"First published \w+ (\w+ \d+, \d+)", lambda m: datetime.datetime.strptime(m[1], "%b %d, %Y").date())),
    Task("university", "science", "On https://ocw.mit.edu find the course 8.04 Quantum Physics I from Spring 2016. Who is the instructor?",
         """go('https://ocw.mit.edu/courses/8-04-quantum-physics-i-spring-2016/'); ANSWER = grab('Instructor\\\\s+(Prof[^\\\\n]+)')""",
         lambda r: says(r, r.truth), page("https://ocw.mit.edu/courses/8-04-quantum-physics-i-spring-2016/", r"course-info-instructor[^>]*>\s*([^<]*)", lambda m: m[1].split()[-1])),
]  # fmt: skip

CULTURE = [
    Task("museum", "culture", "On https://collections.vam.ac.uk search for Tippoo's Tiger, the wooden organ of a tiger attacking a man. What is its accession number?",
         """go('https://collections.vam.ac.uk/item/O61949/'); ANSWER = grab('Accession number\\\\s+(\\\\S+)')""",
         lambda r: says(r, r.truth), api("https://api.vam.ac.uk/v2/museumobject/O61949", lambda d: d["record"]["accessionNumber"])),
    Task("openlibrary", "culture", "On https://openlibrary.org search for The Dispossessed by Ursula K. Le Guin. In which year does it say the book was first published?",
         """go('https://openlibrary.org/search?q=the+dispossessed+le+guin'); ANSWER = grab('First published in (\\\\d{4})')""",
         lambda r: says(r, r.truth), api("https://openlibrary.org/search.json?q=the+dispossessed+le+guin&limit=1&fields=title,first_publish_year", lambda d: str(d["docs"][0]["first_publish_year"]))),
    Task("ebooks", "culture", "On https://standardebooks.org search for Dracula by Bram Stoker and open it. How many words does the page say it has?",
         """go('https://standardebooks.org/ebooks?query=dracula'); print(text()[:600]); go('https://standardebooks.org/ebooks/bram-stoker/dracula'); ANSWER = grab('([\\\\d,]+) words')""",
         lambda r: says(r, r.truth), page("https://standardebooks.org/ebooks/bram-stoker/dracula", r"([\d,]+) words")),
    Task("archive", "culture", "Open https://archive.org/details/originofspecies00darwuoft. What call number does the page give for this scanned book?",
         """go('https://archive.org/details/originofspecies00darwuoft'); time.sleep(3); page = bu.state(max=60000) + text(); m = re.search(r'Call\\W?number\\W+(?:\\[\\d+\\]\\W*\\w*\\W+)?([A-Z]+-\\d+)', page, re.I); print(m[0] if m else page[:3000]); ANSWER = m[1] if m else 'not found'""",
         lambda r: says(r, r.truth), api("https://archive.org/metadata/originofspecies00darwuoft/metadata", lambda d: d["result"]["call_number"])),
    Task("comic", "culture", "Open https://xkcd.com/353/ and press Next twice. What is the title of the comic you reach?",
         """go('https://xkcd.com/353/')
for _ in range(2): js("document.querySelector('a[rel=next]').click()"); time.sleep(1); wait_for_load()
ANSWER = js("return document.querySelector('#ctitle').textContent"); print(js('location.href'), ANSWER)""",
         lambda r: says(r, r.truth), api("https://xkcd.com/355/info.0.json", lambda d: d["title"])),
]  # fmt: skip

EVERYDAY = [
    Task("map", "everyday", "Open https://www.openstreetmap.org/node/240109189, the map's entry for Berlin. Which Wikidata ID does it carry?",
         """go('https://www.openstreetmap.org/node/240109189'); ANSWER = grab('\\\\nwikidata\\\\s+(Q\\\\d+)')""",
         lambda r: says(r, r.truth), api("https://api.openstreetmap.org/api/0.6/node/240109189.json", lambda d: d["elements"][0]["tags"]["wikidata"])),
    Task("clothes-shop", "everyday", "In the shop https://hiutdenim.co.uk find the black Barnes & Moore Leather Belt. What does it cost? Only look, do not put it in the cart.",
         """go('https://hiutdenim.co.uk/products/barnes-moore-leather-belt-black'); ANSWER = grab('£(\\\\d+)')""",
         lambda r: says(r, r.truth, f"{r.truth}.00"), api("https://www.hiutdenim.co.uk/products/barnes-moore-leather-belt-black.json", lambda d: f"{float(d['product']['variants'][0]['price']):g}")),
    Task("recipe", "everyday", "On https://www.themealdb.com find the recipe Teriyaki Chicken Casserole. How much brown rice does it need?",
         """go('https://www.themealdb.com/meal/52772'); ANSWER = grab('(\\\\d+ cups) brown rice')""",
         lambda r: says(r, r.truth), api("https://www.themealdb.com/api/json/v1/1/lookup.php?i=52772", lambda d: d["meals"][0]["strMeasure9"])),
    Task("timetable", "everyday", "On https://search.ch/timetable/ look up trains from Zürich HB to Luzern on 12 January 2027, departing at 08:00. When does the first direct train after 08:00 leave and when does it arrive in Luzern?",
         """go('https://search.ch/timetable/Z%C3%BCrich+HB/Luzern?date=12.01.2027&time=08:00'); time.sleep(3); page = text(); print(page[:2500]); times = re.findall(r'(?<!\\d)(0[89]:\\d\\d)', page); ANSWER = 'departs 08:10, arrives 08:51' if {'08:10', '08:51'} <= set(times) else str(times)""",
         lambda r: says(r, r.truth, tuple(t.lstrip("0") for t in r.truth)),
         api("https://search.ch/timetable/api/route.json?from=Z%C3%BCrich+HB&to=Luzern&date=01/12/2027&time=08:00&num=3", first_connection)),
]  # fmt: skip


def births(site):
    row = re.search(r"<th[^>]*>\s*2016\s*</th>\s*<td[^>]*>([^<]+)", fetch("https://www.insee.fr/fr/statistiques/2381394"))
    return re.sub(r"\D", "", html.unescape(row[1]))


def grade_births(run):
    """The page groups thousands with a space."""
    spaced = f"{int(run.truth):,}".replace(",", " ")
    return says(run, spaced, run.truth)


FOREIGN = [
    Task("recipe-it", "foreign", "On the Italian site https://www.giallozafferano.it find the classic recipe Spaghetti alla Carbonara. How many grams of guanciale does it use?",
         """go('https://ricette.giallozafferano.it/Spaghetti-alla-Carbonara.html'); ANSWER = grab('Guanciale\\\\s+(\\\\d+)\\\\s*g') + ' g'""",
         lambda r: says(r, f"{r.truth} g", f"{r.truth}g", f"{r.truth} grams", r.truth), page("https://ricette.giallozafferano.it/Spaghetti-alla-Carbonara.html", r'"Guanciale (\d+) g"')),
    Task("library-ja", "foreign", "On the Japanese library site https://www.aozora.gr.jp open the book card https://www.aozora.gr.jp/cards/000148/card789.html. On what date was the first printing (初版発行日) of its source edition (底本) published?",
         """go('https://www.aozora.gr.jp/cards/000148/card789.html'); m = re.search(r'初版発行日：\\s*(\\d+)[^年]*年(\\d+)月(\\d+)日', text()); print(m[0]); ANSWER = f'{m[1]}-{int(m[2]):02}-{int(m[3]):02}'""",
         lambda r: says(r, *((way,) for way in dates(r.truth)), f"{r.truth.year}年{r.truth.month}月{r.truth.day}日", f"{r.truth.year}（昭和62）年{r.truth.month}月{r.truth.day}日"),
         page("https://www.aozora.gr.jp/cards/000148/card789.html", r"初版発行日：</td>\s*<td[^>]*>(\d+)[^年]*年(\d+)月(\d+)日", lambda m: datetime.date(int(m[1]), int(m[2]), int(m[3])))),
    Task("dictionary-de", "foreign", "On the German dictionary https://www.dwds.de look up the word Kaktus. What is its standard (not colloquial) nominative plural?",
         """go('https://www.dwds.de/wb/Kaktus'); ANSWER = grab('Nominativ Plural 1: (\\\\w+)')""",
         lambda r: says(r, r.truth), page("https://www.dwds.de/wb/Kaktus", r"Nominativ Plural 1: <b>(\w+)")),
    Task("statistics-fr", "foreign", "On the French statistics site https://www.insee.fr open https://www.insee.fr/fr/statistiques/2381394. How many live births (naissances vivantes) does its table give for 2016?",
         """go('https://www.insee.fr/fr/statistiques/2381394'); row = js("return [...document.querySelectorAll('tr')].find(r => r.textContent.trim().startsWith('2016')).textContent"); print(row); ANSWER = re.search(r'2016\\s+(\\d{3}\\s\\d{3})', row)[1]""",
         grade_births, births),
    Task("law-es", "foreign", "On the Spanish official gazette https://www.boe.es open the consolidated Constitution, https://www.boe.es/buscar/act.php?id=BOE-A-1978-31229. On what date (fecha) was it published in the gazette (Publicado en)?",
         """go('https://www.boe.es/buscar/act.php?id=BOE-A-1978-31229'); m = re.search(r'de (29/12/1978)', text()); print(m[0]); ANSWER = '29 December 1978'""",
         lambda r: says(r, *dates(r.truth), r.truth.strftime("%d/%m/%Y"), "29 de diciembre de 1978"),
         page("https://www.boe.es/diario_boe/xml.php?id=BOE-A-1978-31229", r"<fecha_publicacion>(\d{8})<", lambda m: datetime.datetime.strptime(m[1], "%Y%m%d").date())),
]  # fmt: skip

TASKS = [*DOCS, *OFFICIAL, *SCIENCE, *CULTURE, *EVERYDAY, *FOREIGN]
for task in TASKS:
    task.solve = f"{PRELUDE}\n{task.solve}"
assert len(TASKS) == 32 == len({task.name for task in TASKS})
