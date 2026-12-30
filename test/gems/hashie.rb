# A Mash, which answers methods it never defined.
require "hashie"
p Hashie::Mash.new(a: { b: 1 }).a.b
__END__
1
