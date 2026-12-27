program shop;

{$mode objfpc}{$H+}

type
  TItem = record
    name: string;
    price: longint;
    count: longint;
  end;
  TItems = array of TItem;

  TCounter = class
    steps: longint;
    constructor create(first: longint);
    function next(by: longint): longint; virtual;
  end;

constructor TCounter.create(first: longint);
begin
  steps := first;
end;

function TCounter.next(by: longint): longint;
begin
  steps := steps + by;
  next := steps;
end;

function total(const items: TItems): longint;
var
  i: longint;
begin
  result := 0;
  for i := 0 to high(items) do
    result := result + items[i].price * items[i].count;
end;

function find(const items: TItems; const wanted: string): longint;
var
  i: longint;
begin
  for i := 0 to high(items) do
    if items[i].name = wanted then
      exit(i);
  result := -1;
end;

procedure add(var items: TItems; const name: string; price, count: longint);
begin
  setlength(items, length(items) + 1);
  items[high(items)].name := name;
  items[high(items)].price := price;
  items[high(items)].count := count;
end;

function half(value: double): double;
begin
  half := value / 2;
end;

var
  items: TItems;
  counter: TCounter;
begin
  counter := TCounter.create(3);
  writeln('steps ', counter.next(paramcount + 2));
  counter.free;
  add(items, 'pencil', 2, paramcount + 10);
  add(items, 'notebook', 5, 3);
  writeln('total ', total(items));
  writeln('half ', half(total(items)):0:2);
  if find(items, 'eraser') < 0 then
    writeln('no eraser');
end.
