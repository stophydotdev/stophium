"""The 20 agent tasks bench_agents.py runs, on public pages that hold still. Each task is a kind,
a prompt and the words its final answer must hold, any one of each group, case ignored."""

TASKS = [
    # read and extract
    ("read", "docs", "Open https://docs.python.org/3/library/functools.html and tell me which "
     "call functools.cache is the same as, according to the page.", [["lru_cache(maxsize=None)"]]),
    ("read", "product", "Open https://books.toscrape.com/catalogue/a-light-in-the-attic_1000/index.html "
     "and tell me the book's price and how many are in stock.", [["51.77"], ["22"]]),
    ("read", "article", "Open https://en.wikipedia.org/wiki/Apollo_11 and tell me the date the "
     "lunar module landed on the Moon.", [["July 20, 1969", "20 July 1969"]]),
    ("read", "reference", "Open https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/"
     "Global_Objects/Array/at and tell me what at() returns when the index is below "
     "-array.length.", [["undefined"]]),
    # search, then open a result
    ("search", "wikipedia", "Go to https://en.wikipedia.org, search for Ada Lovelace with the "
     "site's search box, open her article and tell me her father's name.", [["Byron"]]),
    ("search", "quotes tag", "On https://quotes.toscrape.com click the tag 'love' on the home "
     "page, open the author page of the first quote listed and tell me where the author was born.",
     [["Paris"]]),
    ("search", "book category", "On https://books.toscrape.com open the Travel category and "
     "tell me the title and price of its first book.", [["Himalayas"], ["45.17"]]),
    ("search", "docs search", "Go to https://docs.python.org/3/, use the search box to search "
     "for 'pathlib', open the result for the pathlib module and tell me the module's one-line "
     "description.", [["object-oriented filesystem paths"]]),
    # fill and submit a form
    ("form", "pizza order", "On https://httpbin.org/forms/post order a large pizza with "
     "mushroom for customer Ada Lovelace, phone 5551234, delivery instructions 'ring twice', and "
     "submit. Tell me the size and the instructions the server echoed back.",
     [["large"], ["ring twice"]]),
    ("form", "login", "On https://the-internet.herokuapp.com/login sign in as tomsmith with "
     "password SuperSecretPassword! and tell me the message the page shows after.",
     [["logged into a secure area"]]),
    ("form", "bad login", "On https://www.saucedemo.com sign in as standard_user with password "
     "wrong_pass and tell me the error the page shows.",
     [["do not match any user"]]),
    # paginate or load more
    ("paginate", "quotes page 2", "On https://quotes.toscrape.com go to the next page with the "
     "page's own Next link and tell me who wrote the first quote there.", [["Marilyn Monroe"]]),
    ("paginate", "books page 3", "On https://books.toscrape.com use the next button twice and "
     "tell me the title of the first book on page 3.", [["Slow States of Collapse"]]),
    ("paginate", "infinite scroll", "On https://quotes.toscrape.com/scroll scroll until at least "
     "20 quotes have loaded and tell me who wrote the 11th quote.", [["Marilyn Monroe"]]),
    # read a table
    ("table", "largest due", "On https://the-internet.herokuapp.com/tables, in Example 1, who "
     "has the largest amount due, and how much?", [["Jason"], ["100"]]),
    ("table", "w3schools", "On https://www.w3schools.com/html/html_tables.asp find the first "
     "example table and tell me the contact of the company in Austria.", [["Roland Mendel"]]),
    # multi-step flows with 4 or more actions
    ("flow", "checkout", "On https://www.saucedemo.com sign in as standard_user with password "
     "secret_sauce, sort the products by price low to high, add the cheapest to the cart, check "
     "out as Ada Lovelace with zip 10001 and tell me the item total on the overview page.",
     [["7.99"]]),
    ("flow", "add and remove", "On https://the-internet.herokuapp.com/add_remove_elements/ add "
     "four elements, delete one, and tell me how many Delete buttons remain.",
     [["3", "three"]]),
    ("flow", "todos", "On https://demo.playwright.dev/todomvc/ add the todos milk, eggs and "
     "bread, mark eggs as completed, show only active todos and tell me the count the page shows "
     "and which todos are listed.", [["2 items left", "2 item"], ["milk"], ["bread"]]),
    ("flow", "cart", "On https://www.saucedemo.com sign in as standard_user with password "
     "secret_sauce, add the backpack and the bike light to the cart, remove the backpack from "
     "the cart page and tell me what is left in the cart and its price.",
     [["Bike Light"], ["9.99"]]),
]


def passed(task, answer):
    """Whether the answer holds one word of each group the task wants."""
    answer = (answer or "").lower()
    return all(any(word.lower() in answer for word in group) for group in task[3])
