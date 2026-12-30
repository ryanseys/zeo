# Which exception is the cause of which.
begin
  begin; raise "a"; rescue (raise "b"); end
rescue => e
  p e, e.cause
end
begin
  begin; raise "a"; rescue Nope; end
rescue NameError => e
  p e.message, e.cause
end
def t; yield; rescue Exception => e; p [e.class, e.cause&.message]; end
t { begin; raise "a"; rescue; Nope; end }
t { begin; raise "a"; rescue; nope; end }
t { begin; raise "a"; rescue; 1.nope; end }
t { begin; raise "a"; rescue; Integer("z"); end }
t { begin; raise "a"; rescue; String::Nope; end }
t { begin; raise "a"; rescue; 1/0; end }
t { begin; raise "a"; rescue; [].fetch(3); end }
t { begin; raise "a"; rescue; Object.const_get(:Zed); end }
t { begin; raise "a"; rescue; {}.fetch(3); end }
t { begin; raise "a"; rescue; eval("1+"); end }
t { begin; raise "a"; rescue; [1].first(1,2); end }
t { begin; raise "a"; rescue; def m(a)=1; m; end }
t { begin; raise "a"; rescue; throw :x; end }
t { begin; raise "a"; rescue; "a".freeze << "b"; end }
t { begin; raise "a"; rescue; Object.new.instance_variable_get("a"); end }
t { begin; raise "a"; rescue; @@x; end }
t { begin; raise "a"; rescue; Comparable.new; end }
t { begin; raise "a"; rescue; case 1; in 2; end; end }
t { begin; raise "a"; rescue; super; end }
t { begin; raise "a"; rescue; "a".to_sym.unknown; end }
t { begin; raise "a"; rescue; Class.new(Class); end }
t { begin; raise "a"; ensure; nope; end }
# One that has been a cause gets none of its own when it is raised again.
begin
  begin
    raise "first"
  rescue => first
    begin
      raise "second"
    rescue => second
      p second.cause.equal?(first)
      raise first
    end
  end
rescue => e
  p e, e.cause
end
begin
  fresh = RuntimeError.new("fresh")
  begin; raise "other"; rescue; raise fresh; end
rescue => e
  p e, e.cause
end
e = RuntimeError.new
p e.exception(e).equal?(e), e.exception("m").message
__END__
#<RuntimeError: b>
#<RuntimeError: a>
"uninitialized constant Nope"
#<RuntimeError: a>
[NameError, "a"]
[NameError, "a"]
[NoMethodError, "a"]
[ArgumentError, "a"]
[NameError, "a"]
[ZeroDivisionError, "a"]
[IndexError, "a"]
[NameError, "a"]
[KeyError, "a"]
[SyntaxError, "a"]
[ArgumentError, "a"]
[ArgumentError, "a"]
[UncaughtThrowError, "a"]
[FrozenError, "a"]
[NameError, "a"]
[RuntimeError, "a"]
[NoMethodError, "a"]
[NoMatchingPatternError, "a"]
[NoMethodError, "a"]
[NoMethodError, "a"]
[TypeError, "a"]
[NameError, "a"]
true
#<RuntimeError: first>
nil
#<RuntimeError: fresh>
#<RuntimeError: other>
true
"m"
