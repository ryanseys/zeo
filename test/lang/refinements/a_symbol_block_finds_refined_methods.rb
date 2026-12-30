# `&:name` calls the refined method where a `using` covers it.
module Shout
  refine String do
    def shout = upcase + "!"
  end
end
using Shout
p %w[a b].map(&:shout)

p %w[ab cd].map(&:upcase)
p %w[ab cd].each_slice(1).flat_map { |x| x.map(&:shout) }
p({ "a" => 1 }.keys.sort_by(&:shout))
def fwd(&b) = b.call("z")
p fwd(&:shout)
__END__
["A!", "B!"]
["AB", "CD"]
["AB!", "CD!"]
["a"]
"Z!"
