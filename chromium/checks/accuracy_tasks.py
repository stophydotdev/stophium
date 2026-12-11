"""The accuracy eval's tasks: what the agent is asked, where it starts, and what counts as done.

A local task's check is a dict, the end state its page reports with `done`, or a string, the
answer the agent must end its reply with; a live task's, a pattern its whole answer must match.
`{name}` in a local check takes this run's value from `values`, which the pages show too, so no
answer can come from an earlier run.
"""

import random
import re
import string
from pathlib import Path

PAGES = Path(__file__).with_name("accuracy")
RESUME = "Alan Turing\nMathematician. Bletchley Park, 1939-1945.\nManchester, 1948-1954.\n"
UNCHANGED = {"Fix login bug": "Doing", "Update docs": "To do", "Write release notes": "To do", "Ship v2": "Done"}

LOCAL = [
    ("signup", "/signup.html", "Create a Lumen account for Ada Lovelace with the email ada@example.org, country "
     "United Kingdom, and a password of your choice that meets the site's rules.",
     {"name": "Ada Lovelace", "email": "ada@example.org", "country": "GB"}),
    ("plan", "/plan.html", "Choose the Team plan with annual billing, then continue.",
     {"plan": "team", "billing": "annual"}),
    ("autocomplete", "/travel.html", "Search for flights from San José, Costa Rica to Lisbon.",
     {"from": "SJO", "to": "LIS"}),
    ("datepicker", "/booking.html", "Book a room with check-in on 14 March 2027 and check-out on 17 March 2027.",
     {"checkin": "2027-03-14", "checkout": "2027-03-17"}),
    ("iframe", "/support.html", 'Send a support message with the subject Billing and the message "Please resend '
     'invoice 4471".', {"subject": "Billing", "message": "Please resend invoice 4471"}),
    ("crossorigin", "/partner.html", "Get the Orbit Travel voucher code offered on this page.", "{voucher}"),
    ("shadow", "/widget.html", "Subscribe grace@example.org to the Field Notes newsletter, weekly.",
     {"email": "grace@example.org", "often": "weekly"}),
    ("infinite", "/feed.html", "What is the price of the Copper kettle in the new arrivals?", "{price}"),
    ("newtab", "/docs.html", "Find the sandbox API key on the developer site's API keys page.", "{key}"),
    ("upload", "/apply.html", "Apply as Alan Turing and attach the file resume.txt from the working directory.",
     {"name": "Alan Turing", "file": "resume.txt", "size": len(RESUME)}),
    ("dialogs", "/items.html", "Delete the Blue mug listing.", {"deleted": ["Blue mug"]}),
    ("slowload", "/report.html", "Generate the quarterly report and tell me the quarterly revenue.", "{revenue}"),
    ("table", "/staff.html", "What is the total annual salary of everyone in the Engineering department?", "894,000"),
    ("sortpage", "/orders.html", "What is the ID of the oldest order, the one placed earliest?", "{oldest}"),
    ("wizard", "/checkout.html", "Check out with this address: Grace Hopper, 1 Navy Way, Arlington, ZIP 22202. Use "
     "Express shipping and no gift wrap.", {"name": "Grace Hopper", "street": "1 Navy Way", "city": "Arlington",
                                            "zip": "22202", "ship": "express", "gift": False}),
    ("hovermenu", "/portal.html", "How many unpaid invoices does this account have? Billing is under the Account "
     "menu.", "{unpaid}"),
    ("overlay", "/news.html", "Subscribe lin@example.org to the morning briefing, and reject the optional cookies.",
     {"email": "lin@example.org", "cookies": "rejected"}),
    ("slider", "/volume.html", "Set the volume to 35 and the brightness to 70, then save.",
     {"volume": 35, "brightness": 70}),
    ("editor", "/compose.html", 'Send a message to kim@example.org with the subject Lunch and the text "Lunch at '
     'noon?"', {"to": ["kim@example.org"], "subject": "Lunch", "body": "Lunch at noon?"}),
    ("drag", "/board.html", "Move the card Write tests to the Done column.",
     {"where": {"Write tests": "Done", **UNCHANGED}}),
    ("shop", "/shop.html", "Find the trail running shoes that are in stock, not the Pro model, and add them in size "
     "42 to the cart.", {"id": 7, "size": "42"}),
    ("settings", "/settings.html", "Turn off offers and marketing emails, turn on the weekly digest on Fridays, and "
     "turn on dark mode. Save, and leave every other setting as it is.",
     {"news": True, "digest": True, "day": "Friday", "security": True, "marketing": False, "dark": True}),
    ("tabs", "/spec.html", "What battery capacity do the specs list for these headphones?", "{battery} mAh"),
    ("virtualscroll", "/logs.html", "Which node reported the disk quota error in the logs?", "{node}"),
    ("login", "/login.html", "Sign in with username demo and password hunter2-demo, then tell me how many open "
     "tickets there are.", "{tickets}"),
    ("closedshadow", "/promo.html", "Apply the promo code SPRING25 to the cart.", {"code": "SPRING25"}),
    ("stickyfooter", "/terms.html", "Agree to the terms and continue.", {"agreed": True}),
    ("layoutshift", "/files.html", "Download the Q3 report.", {"downloaded": "Q3"}),
    ("nestedframes", "/nest.html", "What balance does the payment widget report for gift card 4111 2222 3333?",
     "{balance}"),
]

LIVE = [
    ("python-docs", "https://docs.python.org/3/", "Using the Python documentation, find which Python version added "
     "the tomllib module.", r"(python )?3\.11"),
    ("mdn-search", "https://developer.mozilla.org/en-US/", "Using the site's search, find MDN's page for HTTP status "
     "418 and report the status text it documents.", r"(418 )?i['’]?m a teapot"),
    ("iana-menus", "https://www.iana.org/", "Find out from IANA's site which RFC reserved example.com for use in "
     "documentation.", r"(rfc ?)?2606"),
    ("crates-spa", "https://crates.io/crates/serde", "What repository URL does the serde crate list?",
     r"(https?://)?(www\.)?github\.com/serde-rs/serde/?"),
    ("wikipedia", "https://en.wikipedia.org/wiki/Mount_Kilimanjaro", "What elevation in metres does the infobox "
     "give for Mount Kilimanjaro?", r"5895 ?(m|metres|meters)?"),
    ("pypi-search", "https://pypi.org/", "Search PyPI for the requests package and report the license it declares.",
     r"(apache software license|apache-2\.0|apache license( version)? 2\.0)( \((apache software license|apache-2\.0)\))?"),
]

PROMPT = """{task}
Start at {url}
Use only the browser tool you have, and read every answer from the page; do not guess.
When you finish, end your reply with one line: `ANSWER: <the answer alone>`, or `ANSWER: done` when the task is an action.
If you cannot finish, end with `ANSWER: failed`."""


def values():
    """This run's answers, shown by the pages and checked against the agent's reply."""
    pick = random.SystemRandom()
    letters = string.ascii_uppercase + string.digits
    return {
        "voucher": "ORBIT-" + "".join(pick.choices(letters, k=5)),
        "price": f"${pick.randint(31, 98)}.{pick.choice([15, 35, 65, 85])}",
        "key": "sk_test_" + "".join(pick.choices("0123456789abcdef", k=12)),
        "revenue": f"${pick.randint(1, 9)},{pick.randint(100, 999)},{pick.randint(100, 999)}",
        "oldest": f"ORD-{pick.randint(1000, 4999)}",
        "unpaid": str(pick.randint(2, 6)),
        "battery": str(pick.randrange(600, 1000, 10)),
        "node": f"n-{pick.randint(31, 39)}",
        "tickets": str(pick.choice([n for n in range(12, 60) if n != 41])),
        "balance": f"${pick.randint(10, 99)}.{pick.choice([5, 25, 50, 75]):02}",
    }


def routes(start):
    """The pages a local task reaches: its start page, the pages it names, and theirs."""
    found, todo = set(), [start.lstrip("/")]
    while todo:
        name = todo.pop()
        if name not in found and (PAGES / name).is_file():
            found.add(name)
            todo += re.findall(r"[\w-]+\.(?:html|json|js)\b", (PAGES / name).read_text())
    return found
