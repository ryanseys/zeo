# A subclass of Proc answers the methods it defines, and still works as a
# block.
class P < Proc; def twice = call + call; def call(*) = super; end
q = P.new { 21 }
p q.twice, q.class, [1].map(&P.new { |x| x + 1 })
begin; q.nope; rescue => e; puts e.message; end
__END__
42
P
[2]
undefined method 'nope' for an instance of P
