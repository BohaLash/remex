"""What `hashlib` replaced in Python 2.5."""

from hashlib import sha1

new = sha = sha1
digest_size, blocksize = 20, 1
