# While a program has one thread, the runtime counts references to a value
# without locking. These values are made and copied then, and afterwards held
# and let go by several threads at once: a count that kept going the unlocked
# way would free one too early or never.
Node = Struct.new(:text, :kids)

shared = {
  "strings" => Array.new(50) { |i| "string #{i}" },
  "nodes" => Array.new(50) { |i| Node.new("node #{i}", [i.to_s, i.to_r / 3, 2**70 + i]) },
  "ranges" => [("a".."e"), (1..2**80)],
  "match" => /(\d+)-(\w+)/.match("12-ab"),
}
copies = shared.values.map(&:dup)
before = shared.inspect

sums = 6.times.map do |t|
  Thread.new do
    seen = 0
    300.times do |i|
      s = shared["strings"][(i + t) % 50]
      n = shared["nodes"][(i * 7 + t) % 50]
      held = [s, n, n.kids, n.kids[2], shared["match"], shared["ranges"]]
      again = held.dup
      held = nil
      seen += again[0].length + again[1].kids.length + again[4][2].length
      Thread.pass if i % 50 == 0
    end
    seen
  end
end.map(&:value)
p sums

p shared.inspect == before
p copies.map(&:class)
shared.clear
p copies[0].last, copies[1].last.text, copies[2].last, copies[3][1]

# And one thread again.
rest = copies.flat_map { |c| c.respond_to?(:to_a) ? c.to_a.first(2) : [c] }
copies = nil
GC.start
p rest.length, rest.first(2)
__END__
[4140, 4140, 4140, 4140, 4140, 4140]
true
[Array, Array, Array, MatchData]
"string 49"
"node 49"
1..1208925819614629174706176
"12"
8
["string 0", "string 1"]
