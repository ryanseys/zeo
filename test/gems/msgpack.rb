# A C extension that round-trips a Hash.
require "msgpack"
p MessagePack.unpack({ "a" => [1, nil] }.to_msgpack)
__END__
{"a" => [1, nil]}
