# An algorithm's own file loads the framework too, wherever it is required.
require "digest/sha2"
p Digest::SHA256.hexdigest("a")[0, 8], Digest::SHA2.new(384).hexdigest("a")[0, 8]
p require("digest"), require("digest/sha2")

def later = require("digest/md5")
p later, Digest::MD5.hexdigest("a")

name = "digest/sha1"
p require(name), Digest::SHA1.hexdigest("a")[0, 8]
__END__
"ca978112"
"54a59b9f"
false
false
true
"0cc175b9c0f1b6a831c399e269772661"
true
"86f7e437"
