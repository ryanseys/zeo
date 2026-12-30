# A class some `remove_const` may take away is still one constant: reopening it
# checks its kind and its superclass, and `::Name` puts it at the top level.

def it(n)
  yield
rescue Exception => e
  puts "#{n}: #{e.class}: #{e.message.lines.map(&:strip).join(" / ").gsub(/\S*\/a_removable/, "FILE")}"
end
it(1) do
  CSN = 123
  class CSN; end
ensure
  Object.send(:remove_const, :CSN)
end
module CX; class A; end; end
it(2) do
  module CX
    class SRB < A
    end
    p SRB.superclass
    class SRB < BasicObject
    end
  end
ensure
  CX.send(:remove_const, :SRB) if defined?(CX::SRB)
end
it(3) do
  module CX
    class SRO < A
    end
    class SRO < Object
    end
  end
ensure
  CX.send(:remove_const, :SRO)
end
it(4) do
  module CX
    class SRQ < A
    end
    class SRQ < A
      p self
    end
    class SRQ
      p self
    end
    module SRQ; end
  end
ensure
  CX.send(:remove_const, :SRQ)
end
it(5) { module CMM; end; class CMM; end }
Object.send(:remove_const, :CMM)
it(6) { CV = 5; module CV; end }
Object.send(:remove_const, :CV)
it(7) { class CKK; end; module CKK; end }
module CX; class R; end; end
Object.send(:remove_const, :R) if defined?(::R)
module CX
  class Sub < R; end
  begin
    -> { class Sub < BasicObject; end }.call
  rescue TypeError => e
    p e
  end
  p Sub.superclass
end
module In
  TOP = -> { class ::DF; end }
  OWN = -> { class DE; end }
end
In::TOP.call
p DF
Object.send(:remove_const, :DF)
In::TOP.call
p DF
In::OWN.call
In.send(:remove_const, :DE)
In::OWN.call
p In::DE, defined?(::DE)
__END__
1: TypeError: CSN is not a class / FILE_class_is_checked_when_reopened.rb:10: previous definition of CSN was here
CX::A
2: TypeError: superclass mismatch for class SRB
3: TypeError: superclass mismatch for class SRO
CX::SRQ
CX::SRQ
4: TypeError: SRQ is not a module / FILE_class_is_checked_when_reopened.rb:39: previous definition of SRQ was here
5: TypeError: CMM is not a class / FILE_class_is_checked_when_reopened.rb:52: previous definition of CMM was here
6: TypeError: CV is not a module / FILE_class_is_checked_when_reopened.rb:54: previous definition of CV was here
7: TypeError: CKK is not a module / FILE_class_is_checked_when_reopened.rb:56: previous definition of CKK was here
#<TypeError: superclass mismatch for class Sub>
CX::R
DF
DF
In::DE
nil
