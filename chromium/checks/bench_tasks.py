"""The 20 agent tasks bench_agents.py runs, on public pages that hold still. Each task is a kind, a
name, a prompt, the words its final answer must hold (any one of each group, case ignored) and a
route. The route is what the task asks the agent to do, checked on the browser itself by
bench_trace.py: `start` matches the one page the agent may load directly, `visit` lists URLs it
must reach in order by clicking or submitting, and `probes` are expressions that must be true in
some page at some moment, polled every 0.3 s, so they test a state the work leaves behind: a
change made and undone inside one script call can not be seen. A run that loads another page by
address fails, whatever it answers."""


def route(start, *visit, probes=()):
    return {"start": start, "visit": list(visit), "probes": list(probes)}


def count(selector, number):
    return f"document.querySelectorAll('{selector}').length === {number}"


SAUCE = r"^https://www\.saucedemo\.com/"
INVENTORY = r"saucedemo\.com/inventory\.html"
CART = r"saucedemo\.com/cart\.html"

TASKS = [
    # read and extract
    ("read", "docs", "Open https://docs.python.org/3/library/functools.html and tell me which "
     "call functools.cache is the same as, according to the page.", [["lru_cache(maxsize=None)"]],
     route(r"docs\.python\.org/3/library/functools\.html")),
    ("read", "product", "Open https://books.toscrape.com/catalogue/a-light-in-the-attic_1000/index.html "
     "and tell me the book's price and how many are in stock.", [["51.77"], ["22"]],
     route(r"a-light-in-the-attic_1000/index\.html")),
    ("read", "article", "Open https://en.wikipedia.org/wiki/Apollo_11 and tell me the date the "
     "lunar module landed on the Moon.", [["July 20, 1969", "20 July 1969"]],
     route(r"en\.wikipedia\.org/wiki/Apollo_11")),
    ("read", "reference", "Open https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/"
     "Global_Objects/Array/at and tell me what at() returns when the index is below "
     "-array.length.", [["undefined"]], route(r"Global_Objects/Array/at")),
    # search, then open a result
    ("search", "wikipedia", "Go to https://en.wikipedia.org, search for Ada Lovelace with the "
     "site's search box, open her article and tell me her father's name.", [["Byron"]],
     route(r"^https://en\.wikipedia\.org/(wiki/Main_Page)?$", r"/wiki/Ada_Lovelace")),
    ("search", "quotes tag", "On https://quotes.toscrape.com click the tag 'love' on the home "
     "page, open the author page of the first quote listed and tell me where the author was born.",
     [["Paris"]], route(r"^https://quotes\.toscrape\.com/$", r"/tag/love/", r"/author/")),
    ("search", "book category", "On https://books.toscrape.com open the Travel category and "
     "tell me the title and price of its first book.", [["Himalayas"], ["45.17"]],
     route(r"^https://books\.toscrape\.com/(index\.html)?$", r"/category/books/travel_2/")),
    ("search", "docs search", "Go to https://docs.python.org/3/, use the search box to search "
     "for 'pathlib', open the result for the pathlib module and tell me the module's one-line "
     "description.", [["object-oriented filesystem paths"]],
     route(r"^https://docs\.python\.org/3/(index\.html)?$", r"search\.html\?q=pathlib",
           r"/library/pathlib\.html")),
    # fill and submit a form
    ("form", "pizza order", "On https://httpbin.org/forms/post order a large pizza with "
     "mushroom for customer Ada Lovelace, phone 5551234, delivery instructions 'ring twice', and "
     "submit. Tell me the size and the instructions the server echoed back.",
     [["large"], ["ring twice"]], route(r"httpbin\.org/forms/post", r"httpbin\.org/post$")),
    ("form", "login", "On https://the-internet.herokuapp.com/login sign in as tomsmith with "
     "password SuperSecretPassword! and tell me the message the page shows after.",
     [["logged into a secure area"]], route(r"herokuapp\.com/login$", r"herokuapp\.com/secure$")),
    ("form", "bad login", "On https://www.saucedemo.com sign in as standard_user with password "
     "wrong_pass and tell me the error the page shows.", [["do not match any user"]],
     route(SAUCE, probes=["/do not match any user/i.test(document.body.innerText)"])),
    # paginate or load more
    ("paginate", "quotes page 2", "On https://quotes.toscrape.com go to the next page with the "
     "page's own Next link and tell me who wrote the first quote there.", [["Marilyn Monroe"]],
     route(r"^https://quotes\.toscrape\.com/$", r"/page/2/")),
    ("paginate", "books page 3", "On https://books.toscrape.com use the next button twice and "
     "tell me the title of the first book on page 3.", [["Slow States of Collapse"]],
     route(r"^https://books\.toscrape\.com/(index\.html)?$", r"/catalogue/page-2\.html",
           r"/catalogue/page-3\.html")),
    ("paginate", "infinite scroll", "On https://quotes.toscrape.com/scroll scroll until at least "
     "20 quotes have loaded and tell me who wrote the 11th quote.", [["Marilyn Monroe"]],
     route(r"quotes\.toscrape\.com/scroll", probes=["document.querySelectorAll('.quote').length >= 20"])),
    # read a table
    ("table", "largest due", "On https://the-internet.herokuapp.com/tables, in Example 1, who "
     "has the largest amount due, and how much?", [["Jason"], ["100"]],
     route(r"herokuapp\.com/tables")),
    ("table", "w3schools", "On https://www.w3schools.com/html/html_tables.asp find the first "
     "example table and tell me the contact of the company in Austria.", [["Roland Mendel"]],
     route(r"w3schools\.com/html/html_tables\.asp")),
    # multi-step flows with 4 or more actions
    ("flow", "checkout", "On https://www.saucedemo.com sign in as standard_user with password "
     "secret_sauce, sort the products by price low to high, add the cheapest to the cart, check "
     "out as Ada Lovelace with zip 10001 and tell me the item total on the overview page.",
     [["7.99"]],
     route(SAUCE, INVENTORY, CART, r"checkout-step-one\.html", r"checkout-step-two\.html")),
    ("flow", "add and remove", "On https://the-internet.herokuapp.com/add_remove_elements/ add "
     "four elements, delete one, and tell me how many Delete buttons remain.",
     [["3", "three"]],
     route(r"herokuapp\.com/add_remove_elements/", probes=[count(".added-manually", 3)])),
    ("flow", "todos", "On https://demo.playwright.dev/todomvc/ add the todos milk, eggs and "
     "bread, mark eggs as completed, show only active todos and tell me the count the page shows "
     "and which todos are listed.", [["2 items left", "2 item"], ["milk"], ["bread"]],
     route(r"demo\.playwright\.dev/todomvc/", probes=[
         "location.hash === '#/active' && document.querySelectorAll('.todo-list li').length === 2 "
         "&& /^2 items? left/.test(document.querySelector('.todo-count').innerText)"])),
    ("flow", "cart", "On https://www.saucedemo.com sign in as standard_user with password "
     "secret_sauce, add the backpack and the bike light to the cart, remove the backpack from "
     "the cart page and tell me what is left in the cart and its price.",
     [["Bike Light"], ["9.99"]],
     route(SAUCE, INVENTORY, CART, probes=[count(".cart_item", 1)])),
]


def passed(task, answer):
    """Whether the answer holds one word of each group the task wants."""
    answer = (answer or "").lower()
    return all(any(word.lower() in answer for word in group) for group in task[3])
