# What `else` raises is past the clauses of its own `begin`.
def a
  begin
    p 1
  rescue Exception
    p :no
  else
    p 2
    raise ArgumentError, "else"
  end
end
begin; a; rescue ArgumentError; p $!; end
f = -> do
  begin
    :x
  rescue Exception
    p :no
  else
    raise ArgumentError, "else2"
  end
end
begin; f.call; rescue ArgumentError; p $!; end
def b
  p 1
rescue Exception
  p :no
else
  raise ArgumentError, "else3"
ensure
  p :ens
end
begin; b; rescue ArgumentError; p $!; end
class NoneSuch < Exception; end
g = -> do
  begin
    [] << :one
  rescue Exception
    p :no
  else
    [] << :two
    raise NoneSuch, "an error from else"
  end
end
begin; g.call; rescue NoneSuch; p $!; end
__END__
1
2
#<ArgumentError: else>
#<ArgumentError: else2>
1
:ens
#<ArgumentError: else3>
#<NoneSuch: an error from else>
