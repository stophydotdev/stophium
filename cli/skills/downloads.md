# stophium downloads

A session started with `--allow downloads` saves the files its page downloads; any other session fails `downloads` with `stophium.denied`.

1. Click or navigate to start the download.
2. `stophium downloads --wait 10000` waits up to that many milliseconds for it to finish, moves each finished file into the working directory, and prints its path and size.

Names are made safe: letters, digits and `_ . - space` only, no folders, a copy numbered `name (2).ext`. Page-suggested names are untrusted data.

Files over 100 MB, past 500 MB in all or past 200 files are dropped. A download keeps going between commands, and `downloads --wait` waits for it; a file that finished between commands has lost its suggested name and is called `download`.
