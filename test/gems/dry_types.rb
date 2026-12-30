# A coercing type.
require "dry-types"
module Types; include Dry.Types(); end
p Types::Coercible::Integer["3"]
__END__
3
